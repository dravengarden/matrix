//! Account metadata, membership, links and quota evidence. Operations which
//! participate in another domain's commit stay on its transaction.
use super::*;
use crate::model::short_id::mint_m;
use crate::store::provider_accounts::registry_rows::{RegistryRow, RegistryRows as _};
use anyhow::ensure;

// Keep the raw link even when a provenance check fails. A broken non-null
// link must never be mistaken for a pending credential.
const LINKS: &str = "SELECT m.account_id,m.vendor,m.kind,m.credential_schema,
    m.credential_lifecycle,m.fingerprint,m.identity_version,m.identity_scope,p.entitlement_id,
    i.identity_id,i.revision,l.primary_identity_id,i.handle,q.quota_pool_id,q.meter_kind
    FROM account_metadata m
    LEFT JOIN provider_accounts p USING(owner_user_id,account_id)
    LEFT JOIN entitlements e ON e.owner_user_id=m.owner_user_id AND e.entitlement_id=p.entitlement_id
        AND e.vendor=m.vendor AND e.kind=m.kind AND e.source_account_id=m.account_id
    LEFT JOIN identities i ON i.owner_user_id=m.owner_user_id AND i.identity_id=e.identity_id
        AND i.vendor=m.vendor AND i.source_account_id=m.account_id
    LEFT JOIN identity_links l ON l.owner_user_id=i.owner_user_id AND l.member_identity_id=i.identity_id AND l.vendor=i.vendor
    LEFT JOIN quota_pools q ON q.owner_user_id=m.owner_user_id AND q.entitlement_id=e.entitlement_id
    WHERE m.owner_user_id=$1 AND (m.fingerprint IS NULL OR m.fingerprint <> '')";

impl Store {
    pub async fn account_groups(
        &self,
        owner: &str,
        registry: &Registry,
        method: impl Fn(&str) -> Option<Method>,
    ) -> Result<BTreeMap<String, Group>> {
        // Read membership and links from one snapshot. Legacy JSON may omit
        // defaults or use a different field order, so compare it semantically.
        let rows: Vec<Link> = both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            let Some(row) = tx.registry_row(owner).await? else {
                return Ok(BTreeMap::new());
            };
            if &row.registry()? != registry || row.revision != registry.revision {
                return Ok(BTreeMap::new());
            }
            let rows = sql::query_as(&format!("{LINKS} ORDER BY m.account_id"))
                .bind(owner)
                .fetch_all(&mut *tx)
                .await?;
            sql::commit(tx).await?;
            rows
        });
        let mut groups = verified_groups(registry, &rows, &method);
        let roots: BTreeMap<_, _> = groups
            .values()
            .filter(|g| g.primary_identity_id.is_none())
            .map(|g| (g.identity_id.clone(), g.vendor.clone()))
            .collect();
        for group in groups.values_mut() {
            if group
                .primary_identity_id
                .as_ref()
                .is_some_and(|id| roots.get(id) != Some(&group.vendor))
            {
                group.primary_identity_id = None;
            }
        }
        Ok(groups)
    }

    pub(super) async fn link_account(
        &self,
        owner: &str,
        revision: i64,
        account: &Account,
        method: &Method,
    ) -> Result<Outcome> {
        let begin = match &self.backend {
            StorageBackend::Postgres(_) => "BEGIN",
            StorageBackend::Sqlite(_) => "BEGIN IMMEDIATE",
        };
        let id = account.id.as_str();
        both!(self, db, {
            let mut tx = sql::labeled_begin(&db.pool, begin, "identities::link_account").await?;
            let Some(row) = tx
                .registry_row_for_change(owner)
                .await?
                .filter(|row| row.revision == revision)
            else {
                return Ok(Outcome::Retry);
            };
            let registry = row.registry()?;
            if registry.revision != revision || members(&registry).get(id) != Some(&Some(account)) {
                return Ok(Outcome::Retry);
            }
            let query = format!("{LINKS} AND m.account_id=$2");
            let rows: Vec<Link> = sql::query_as(&query)
                .bind(owner)
                .bind(id)
                .fetch_all(&mut *tx)
                .await?;
            let Some(row) = rows.first().filter(|r| r.matches(account, method)) else {
                return Ok(Outcome::Deferred);
            };
            if row.entitlement_id.is_some() {
                return Ok(if validated(&rows).is_some() {
                    Outcome::Complete
                } else {
                    Outcome::Inconsistent
                });
            }
            sql::query("INSERT INTO provider_accounts(owner_user_id,account_id) VALUES ($1,$2) ON CONFLICT DO NOTHING")
                .bind(owner).bind(id).execute(&mut *tx).await?;

            // A natural-key conflict is reusable only after checking provenance.
            // A primary-key collision leaves no natural-key row, so mint again.
            macro_rules! resolve {
                ($prefix:literal,$lookup:literal,[$($key:expr),*],$insert:literal,[$($field:expr),*]) => {{
                    let mut attempts=0;
                    loop {
                        let existing:Option<(String,bool)>=sql::query_as($lookup).bind(owner)$(.bind($key))*.fetch_optional(&mut *tx).await?;
                        if let Some((key,valid))=existing {
                            if !valid || !is_prefixed_crockford(&key,$prefix,TIER_M) {return Ok(Outcome::Inconsistent)}
                            break key
                        }
                        attempts+=1;
                        ensure!(attempts<=8,"group ID collision limit");
                        let key=mint_m($prefix);
                        if sql::query($insert).bind(owner).bind(&key)$(.bind($field))*.execute(&mut *tx).await?.rows_affected()==1 {
                            break key
                        }
                    }
                }};
            }
            let identity=resolve!("idn",
                "SELECT identity_id,vendor=$3 FROM identities WHERE owner_user_id=$1 AND source_account_id=$2",
                [id,&row.vendor],
                "INSERT INTO identities(owner_user_id,identity_id,vendor,handle,display_label,source_account_id,revision)
                    VALUES ($1,$2,$3,$4,$4,$5,1) ON CONFLICT DO NOTHING",
                [&row.vendor,&account.label,id]);
            let entitlement=resolve!("ent",
                "SELECT entitlement_id,(vendor=$3 AND identity_id=$4 AND kind=$5) FROM entitlements WHERE owner_user_id=$1 AND source_account_id=$2",
                [id,&row.vendor,&identity,&row.kind],
                "INSERT INTO entitlements(owner_user_id,entitlement_id,identity_id,vendor,kind,source_account_id,revision)
                    VALUES ($1,$2,$3,$4,$5,$6,1) ON CONFLICT DO NOTHING",
                [&identity,&row.vendor,&row.kind,id]);
            resolve!("qpl",
                "SELECT quota_pool_id,TRUE FROM quota_pools WHERE owner_user_id=$1 AND entitlement_id=$2 AND meter_kind='unknown'",
                [&entitlement],
                "INSERT INTO quota_pools(owner_user_id,quota_pool_id,entitlement_id,meter_kind,revision)
                    VALUES ($1,$2,$3,'unknown',1) ON CONFLICT DO NOTHING",
                [&entitlement]);
            if sql::query("UPDATE provider_accounts SET entitlement_id=$3 WHERE owner_user_id=$1 AND account_id=$2 AND entitlement_id IS NULL")
                .bind(owner).bind(id).bind(entitlement).execute(&mut *tx).await?.rows_affected()!=1 {
                return Ok(Outcome::Retry);
            }
            sql::commit(tx).await?;
            Ok(Outcome::Linked)
        })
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
            let row = RegistryRow::found(tx.registry_row_for_change(owner).await?)?;
            let previous:Option<String>=sql::query_scalar("SELECT request FROM identity_link_operations WHERE owner_user_id=$1 AND operation_id=$2").bind(owner).bind(&change.operation_id).fetch_optional(&mut *tx).await?;
            if let Some(previous) = previous {
                ensure!(request == previous, "operation conflict");
                sql::commit(tx).await?;
                return Ok(());
            }
            let registry = row.registry()?;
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

impl Store {
    /// A verifier must supply the exact observation and a vendor-qualified
    /// upstream key. A conflicting assertion cannot overwrite prior evidence.
    pub async fn record_verified_pool(
        &self,
        owner: &str,
        account: &str,
        meter: &str,
        observed: i64,
        key: &str,
    ) -> Result<()> {
        ensure!(
            observed > 0
                && !meter.trim().is_empty()
                && !meter.eq_ignore_ascii_case("unknown")
                && !key.trim().is_empty(),
            "incomplete evidence"
        );
        both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            // Mint a meter-specific sibling, never promote the P1 unknown pool.
            sql::query("INSERT INTO quota_pools(owner_user_id,quota_pool_id,entitlement_id,meter_kind,revision)
                SELECT p.owner_user_id,$3,p.entitlement_id,$4,1 FROM provider_accounts p
                JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id AND e.source_account_id=p.account_id
                JOIN identities i ON i.owner_user_id=e.owner_user_id AND i.identity_id=e.identity_id AND i.vendor=e.vendor AND i.source_account_id=p.account_id
                WHERE p.owner_user_id=$1 AND p.account_id=$2
                ON CONFLICT(owner_user_id,entitlement_id,meter_kind) DO NOTHING")
                .bind(owner).bind(account).bind(mint_m("qpl")).bind(meter).execute(&mut *tx).await?;
            let digest = crate::digest::hex_sha256(&serde_json::to_vec(&(owner, key))?);
            let stored=sql::query("INSERT INTO quota_observation_pools(owner_user_id,quota_pool_id,meter,observed_at_ms,verified_pool_key)
                SELECT q.owner_user_id,q.quota_pool_id,$3,$4,$5 FROM quota_pools q
                JOIN provider_accounts p ON p.owner_user_id=q.owner_user_id AND p.entitlement_id=q.entitlement_id
                WHERE p.owner_user_id=$1 AND p.account_id=$2 AND q.meter_kind=$3 AND q.meter_kind<>'unknown'
                ON CONFLICT(owner_user_id,quota_pool_id,meter,observed_at_ms) DO UPDATE SET verified_pool_key=excluded.verified_pool_key
                WHERE quota_observation_pools.verified_pool_key=excluded.verified_pool_key")
                .bind(owner).bind(account).bind(meter).bind(observed).bind(digest).execute(&mut *tx).await?;
            ensure!(stored.rows_affected() == 1, "pool evidence mismatch");
            sql::commit(tx).await?;
            Ok(())
        })
    }

    pub async fn verified_pools(
        &self,
        owner: &str,
        account: &str,
        observed: i64,
    ) -> Result<BTreeMap<String, String>> {
        let query="SELECT v.meter,v.verified_pool_key FROM quota_observation_pools v
        JOIN quota_pools q ON q.owner_user_id=v.owner_user_id AND q.quota_pool_id=v.quota_pool_id AND q.meter_kind=v.meter
        JOIN entitlements e ON e.owner_user_id=q.owner_user_id AND e.entitlement_id=q.entitlement_id
        JOIN provider_accounts p ON p.owner_user_id=e.owner_user_id AND p.entitlement_id=e.entitlement_id AND p.account_id=e.source_account_id
        WHERE v.owner_user_id=$1 AND p.account_id=$2 AND v.observed_at_ms=$3 AND q.meter_kind<>'unknown'";
        let rows: Vec<(String, String)> = both!(self, db, {
            sql::query_as(query)
                .bind(owner)
                .bind(account)
                .bind(observed)
                .fetch_all(&db.pool)
                .await?
        });
        Ok(rows.into_iter().collect())
    }
}

macro_rules! ensure_account_entitlement_tx {
    ($tx:expr, $owner:expr, $account_id:expr, $provider_key:expr, $label:expr) => {{
        use crate::model::short_id::{TIER_M, is_prefixed_crockford, mint_m};
        sql::query(
            "INSERT INTO provider_accounts(owner_user_id,account_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind($owner)
        .bind($account_id)
        .execute(&mut *$tx)
        .await?;
        let existing_ent: Option<String> = sql::query_scalar(
            "SELECT entitlement_id FROM provider_accounts WHERE owner_user_id=$1 AND account_id=$2",
        )
        .bind($owner)
        .bind($account_id)
        .fetch_optional(&mut *$tx)
        .await?
        .flatten();
        if let Some(ent) = existing_ent {
            ent
        } else {
            let identity_id = loop {
                let existing: Option<(String, bool)> = sql::query_as(
                    "SELECT identity_id, vendor=$3 FROM identities WHERE owner_user_id=$1 AND source_account_id=$2",
                )
                .bind($owner)
                .bind($account_id)
                .bind($provider_key)
                .fetch_optional(&mut *$tx)
                .await?;
                if let Some((idn, ok)) = existing {
                    ensure!(ok && is_prefixed_crockford(&idn, "idn", TIER_M), "inconsistent account identity");
                    break idn;
                }
                let idn = mint_m("idn");
                if sql::query(
                    "INSERT INTO identities(owner_user_id,identity_id,vendor,handle,display_label,source_account_id,revision) VALUES($1,$2,$3,$4,$4,$5,1) ON CONFLICT DO NOTHING",
                )
                .bind($owner)
                .bind(&idn)
                .bind($provider_key)
                .bind($label)
                .bind($account_id)
                .execute(&mut *$tx)
                .await?
                .rows_affected()
                    == 1
                {
                    break idn;
                }
            };
            let entitlement_id = loop {
                let existing: Option<(String, bool)> = sql::query_as(
                    "SELECT entitlement_id, (vendor=$3 AND identity_id=$4 AND kind='api_key') FROM entitlements WHERE owner_user_id=$1 AND source_account_id=$2",
                )
                .bind($owner)
                .bind($account_id)
                .bind($provider_key)
                .bind(&identity_id)
                .fetch_optional(&mut *$tx)
                .await?;
                if let Some((ent, ok)) = existing {
                    ensure!(ok && is_prefixed_crockford(&ent, "ent", TIER_M), "inconsistent account entitlement");
                    break ent;
                }
                let ent = mint_m("ent");
                if sql::query(
                    "INSERT INTO entitlements(owner_user_id,entitlement_id,identity_id,vendor,kind,source_account_id,revision) VALUES($1,$2,$3,$4,'api_key',$5,1) ON CONFLICT DO NOTHING",
                )
                .bind($owner)
                .bind(&ent)
                .bind(&identity_id)
                .bind($provider_key)
                .bind($account_id)
                .execute(&mut *$tx)
                .await?
                .rows_affected()
                    == 1
                {
                    break ent;
                }
            };
            let qpl_exists: Option<String> = sql::query_scalar(
                "SELECT quota_pool_id FROM quota_pools WHERE owner_user_id=$1 AND entitlement_id=$2 AND meter_kind='unknown'",
            )
            .bind($owner)
            .bind(&entitlement_id)
            .fetch_optional(&mut *$tx)
            .await?;
            if qpl_exists.is_none() {
                let qpl = mint_m("qpl");
                sql::query(
                    "INSERT INTO quota_pools(owner_user_id,quota_pool_id,entitlement_id,meter_kind,revision) VALUES($1,$2,$3,'unknown',1) ON CONFLICT DO NOTHING",
                )
                .bind($owner)
                .bind(&qpl)
                .bind(&entitlement_id)
                .execute(&mut *$tx)
                .await?;
            }
            sql::query(
                "UPDATE provider_accounts SET entitlement_id=$3 WHERE owner_user_id=$1 AND account_id=$2 AND entitlement_id IS NULL",
            )
            .bind($owner)
            .bind($account_id)
            .bind(&entitlement_id)
            .execute(&mut *$tx)
            .await?;
            entitlement_id
        }
    }};
}

pub(in crate::store) use ensure_account_entitlement_tx;

macro_rules! project_metadata {
    ($conn:expr, $owner:expr, $account:expr, $vendor:expr, $kind:expr, $schema:expr, $custody:expr, $lifecycle:expr, $provider:expr, $fingerprint:expr, $pinned:expr) => {
        $crate::store::observed_sql::query(
            "INSERT INTO account_metadata(owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint)
                VALUES ($1,$2,$3,$4,$5,$6,$7,1,$8,$9)
                ON CONFLICT(owner_user_id,account_id) DO UPDATE SET
                  custody=CASE WHEN $10 AND excluded.kind='subscription' AND excluded.custody='machine_native'
                    AND account_metadata.kind='subscription' AND account_metadata.custody='portable'
                    THEN 'machine_native' ELSE account_metadata.custody END,
                  credential_lifecycle=CASE WHEN account_metadata.identity_version=1
                    AND account_metadata.credential_lifecycle IN ('unset','ready')
                    THEN excluded.credential_lifecycle ELSE account_metadata.credential_lifecycle END,
                  fingerprint=CASE WHEN account_metadata.identity_version=1
                    THEN COALESCE(account_metadata.fingerprint,excluded.fingerprint) ELSE account_metadata.fingerprint END",
        )
            .bind($owner)
            .bind($account)
            .bind($vendor)
            .bind($kind)
            .bind($schema)
            .bind($custody)
            .bind($lifecycle)
            .bind($provider)
            .bind($fingerprint)
            .bind($pinned)
            .execute($conn)
            .await?
    };
}
pub(in crate::store) use project_metadata;

macro_rules! identity_revision {
    ($conn:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query_scalar(
            "SELECT i.revision FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id JOIN identities i ON i.owner_user_id=e.owner_user_id AND i.identity_id=e.identity_id WHERE p.owner_user_id=$1 AND p.account_id=$2",
        )
            .bind($owner)
            .bind($account)
            .fetch_one($conn)
            .await?
    };
}
pub(in crate::store) use identity_revision;

macro_rules! lock_identities {
    ($conn:expr, $owner:expr) => {
        $crate::store::observed_sql::query(
            "UPDATE identities SET revision=revision WHERE owner_user_id=$1",
        )
        .bind($owner)
        .execute($conn)
        .await?
    };
}
pub(in crate::store) use lock_identities;

macro_rules! identity_handle {
    ($conn:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query_as(
            "SELECT i.handle,e.kind,i.revision FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id JOIN identities i ON i.owner_user_id=e.owner_user_id AND i.identity_id=e.identity_id AND i.vendor=e.vendor WHERE p.owner_user_id=$1 AND p.account_id=$2 AND i.handle IS NOT NULL",
        )
            .bind($owner)
            .bind($account)
            .fetch_optional($conn)
            .await?
    };
}
pub(in crate::store) use identity_handle;

macro_rules! set_agent_use {
    ($conn:expr, $value:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query(
            "UPDATE account_metadata SET agent_initiated_use=$1 WHERE owner_user_id=$2 AND account_id=$3",
        )
            .bind($value)
            .bind($owner)
            .bind($account)
            .execute($conn)
            .await?
    };
}
pub(in crate::store) use set_agent_use;

macro_rules! grant_metadata {
    ($conn:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query_as(
            "SELECT vendor, kind, credential_schema, custody, credential_lifecycle, identity_scope \
             FROM account_metadata WHERE owner_user_id=$1 AND account_id=$2",
        )
        .bind($owner)
        .bind($account)
        .fetch_optional($conn)
        .await?
    };
}
pub(in crate::store) use grant_metadata;

macro_rules! grant_entitlement {
    ($conn:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query_as(
            "SELECT e.entitlement_id, e.vendor, e.kind, e.source_account_id \
             FROM provider_accounts pa \
             JOIN entitlements e \
               ON e.owner_user_id = pa.owner_user_id \
              AND e.entitlement_id = pa.entitlement_id \
             WHERE pa.owner_user_id=$1 AND pa.account_id=$2",
        )
        .bind($owner)
        .bind($account)
        .fetch_optional($conn)
        .await?
    };
}
pub(in crate::store) use grant_entitlement;

macro_rules! entitlement {
    ($conn:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query_scalar(
            "SELECT p.entitlement_id FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id WHERE p.owner_user_id=$1 AND p.account_id=$2 AND p.entitlement_id IS NOT NULL",
        )
            .bind($owner)
            .bind($account)
            .fetch_optional($conn)
            .await?
    };
}
pub(in crate::store) use entitlement;

macro_rules! entitlements {
    ($conn:expr, $owner:expr) => {
        $crate::store::observed_sql::query_as(
            "SELECT p.account_id, p.entitlement_id FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id WHERE p.owner_user_id=$1 AND p.entitlement_id IS NOT NULL ORDER BY p.account_id",
        )
            .bind($owner)
            .fetch_all($conn)
            .await?
    };
}
pub(in crate::store) use entitlements;

macro_rules! custom_metadata {
    ($conn:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query_as(
            "SELECT vendor,kind,credential_schema,custody,credential_lifecycle FROM account_metadata WHERE owner_user_id=$1 AND account_id=$2",
        )
            .bind($owner)
            .bind($account)
            .fetch_optional($conn)
            .await?
    };
}
pub(in crate::store) use custom_metadata;

macro_rules! custom_accounts {
    ($conn:expr, $owner:expr, $vendor:expr) => {
        $crate::store::observed_sql::query_scalar(
            "SELECT account_id FROM account_metadata WHERE owner_user_id=$1 AND vendor=$2 AND kind='api_key' AND credential_schema='ordinary-api-key-v1' AND custody='portable' AND credential_lifecycle='ready' ORDER BY account_id",
        )
            .bind($owner)
            .bind($vendor)
            .fetch_all($conn)
            .await?
    };
}
pub(in crate::store) use custom_accounts;

macro_rules! insert_custom_metadata {
    ($conn:expr, $owner:expr, $account:expr, $vendor:expr) => {
        $crate::store::observed_sql::query(
            "INSERT INTO account_metadata(owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint,agent_initiated_use) VALUES($1,$2,$3,'api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,NULL)",
        )
            .bind($owner)
            .bind($account)
            .bind($vendor)
            .execute($conn)
            .await?
    };
}
pub(in crate::store) use insert_custom_metadata;

macro_rules! account_vendor {
    ($conn:expr, $owner:expr, $account:expr) => {
        $crate::store::observed_sql::query_scalar(
            "SELECT vendor FROM account_metadata WHERE owner_user_id=$1 AND account_id=$2",
        )
        .bind($owner)
        .bind($account)
        .fetch_one($conn)
        .await?
    };
}
pub(in crate::store) use account_vendor;

// Look up only the owner/account pairs selected by the caller. Keep the
// number of bound parameters below even the older SQLite limit.
macro_rules! ready_vendors {
    ($tx:expr, $keys:expr) => {{
        let mut vendors = std::collections::BTreeMap::new();
        for keys in $keys.chunks(400) {
            let pairs = (0..keys.len())
                .map(|i| format!("(${},${})", 2 * i + 1, 2 * i + 2))
                .collect::<Vec<_>>()
                .join(",");
            let statement = format!(
                "SELECT owner_user_id,account_id,vendor FROM account_metadata
                 WHERE (owner_user_id,account_id) IN (VALUES {pairs})
                 AND credential_lifecycle='ready' AND kind='api_key' AND custody='portable'"
            );
            let mut query = $crate::store::observed_sql::query_as(&statement);
            for &(owner, account) in keys {
                query = query.bind(owner).bind(account);
            }
            let rows: Vec<(String, String, String)> = query.fetch_all(&mut *$tx).await?;
            for (owner, account, vendor) in rows {
                vendors.insert((owner, account), vendor);
            }
        }
        vendors
    }};
}
pub(in crate::store) use ready_vendors;

macro_rules! account_vendors {
    ($conn:expr, $owner:expr) => {
        $crate::store::observed_sql::query_as(
            "SELECT vendor,account_id FROM account_metadata WHERE owner_user_id=$1 ORDER BY vendor,account_id",
        )
            .bind($owner)
            .fetch_all($conn)
            .await?
    };
}
pub(in crate::store) use account_vendors;

#[cfg(test)]
#[tokio::test]
async fn sqlite_identity_rows_keep_owner_pairs_and_transaction() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts")).await?;
    store.migrate().await?;
    let StorageBackend::Sqlite(db) = &store.backend else {
        unreachable!()
    };
    let mut tx = sql::begin(&db.pool).await?;
    for owner in ["a", "b"] {
        tx.create_registry(owner, &Registry::default()).await?;
        insert_custom_metadata!(&mut *tx, owner, "shared", owner);
        insert_custom_metadata!(&mut *tx, owner, "other", owner);
    }
    let keys = [("a", "shared"), ("b", "other")];
    let vendors = ready_vendors!(tx, keys);
    assert_eq!(vendors.len(), 2);
    for (owner, id) in keys {
        assert_eq!(vendors[&(owner.to_owned(), id.to_owned())], owner);
    }
    tx.rollback().await?;
    assert!(store.account_registry("a").await?.is_none());
    Ok(())
}
