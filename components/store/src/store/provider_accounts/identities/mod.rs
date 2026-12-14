//! Optional enrichment only. Registry membership and signed methods remain authoritative.
use super::{Account, Registry, StorageBackend, Store, sql};
use crate::model::short_id::{TIER_M, is_prefixed_crockford, mint_m};
use anyhow::{Result, ensure};
use cowboy_provider_sdk::backend::{CredentialKind, legacy_backend};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct Group {
    pub identity_id: String,
    pub revision: i64,
    pub linkable: bool,
    pub primary_identity_id: Option<String>,
    pub vendor: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    pub entitlement_id: String,
    pub kind: String,
    pub quota_pool_ids: Vec<String>,
}

pub struct Method {
    pub kind: CredentialKind,
    pub schema: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub linked: usize,
    pub complete: usize,
    pub deferred: usize,
    pub inconsistent: usize,
}

enum Outcome {
    Linked,
    Complete,
    Deferred,
    Inconsistent,
    Retry,
}

#[derive(sqlx::FromRow)]
struct Link {
    account_id: String,
    vendor: String,
    kind: String,
    credential_schema: String,
    credential_lifecycle: String,
    fingerprint: Option<String>,
    identity_version: i64,
    identity_scope: String,
    entitlement_id: Option<String>,
    identity_id: Option<String>,
    revision: Option<i64>,
    primary_identity_id: Option<String>,
    handle: Option<String>,
    quota_pool_id: Option<String>,
    meter_kind: Option<String>,
}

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

impl Link {
    fn matches(&self, a: &Account, method: &Method) -> bool {
        let kind = match method.kind {
            CredentialKind::ApiKey => "api_key",
            CredentialKind::Subscription => "subscription",
        };
        !a.revoking
            && !a.id.is_default()
            && !matches!(self.credential_lifecycle.as_str(), "revoking" | "revoked")
            && legacy_backend(&a.provider_id)
                .and_then(|b| b.split_once('.'))
                .is_some_and(|(_, v)| v == self.vendor)
            && self.kind == kind
            && !method.schema.is_empty()
            && self.credential_schema == method.schema
            && match self.identity_version {
                1 => self.identity_scope == a.provider_id,
                2 => self.identity_scope == self.credential_schema,
                _ => false,
            }
    }
}

fn validated(rows: &[Link]) -> Option<Group> {
    let first = rows.first()?;
    let identity_id = first.identity_id.as_ref()?;
    let entitlement_id = first.entitlement_id.as_ref()?;
    if !is_prefixed_crockford(identity_id, "idn", TIER_M)
        || !is_prefixed_crockford(entitlement_id, "ent", TIER_M)
        || !rows
            .iter()
            .any(|r| r.meter_kind.as_deref() == Some("unknown"))
    {
        return None;
    }
    let mut quota_pool_ids = Vec::new();
    for row in rows {
        let id = row.quota_pool_id.as_ref()?;
        if !is_prefixed_crockford(id, "qpl", TIER_M) {
            return None;
        }
        quota_pool_ids.push(id.clone());
    }
    quota_pool_ids.sort();
    Some(Group {
        identity_id: identity_id.clone(),
        revision: first.revision?,
        linkable: matches!(first.credential_lifecycle.as_str(), "ready" | "expiring"),
        primary_identity_id: first.primary_identity_id.clone(),
        entitlement_id: entitlement_id.clone(),
        vendor: first.vendor.clone(),
        handle: first.handle.clone(),
        kind: first.kind.clone(),
        quota_pool_ids,
    })
}

macro_rules! both {
    ($store:expr, $db:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

fn members(registry: &Registry) -> BTreeMap<&str, Option<&Account>> {
    let mut result = BTreeMap::new();
    for account in &registry.accounts {
        result
            .entry(account.id.as_str())
            .and_modify(|v| *v = None)
            .or_insert(Some(account));
    }
    result
}

mod overlay;
mod pools;
pub use overlay::IdentityChange;
pub(super) use overlay::detach_revoked;
fn verified_groups(
    registry: &Registry,
    rows: &[Link],
    method: &impl Fn(&str) -> Option<Method>,
) -> BTreeMap<String, Group> {
    let accounts = members(registry);
    let mut groups = BTreeMap::new();
    for chunk in rows.chunk_by(|a, b| a.account_id == b.account_id) {
        let row = &chunk[0];
        if let Some(Some(account)) = accounts.get(row.account_id.as_str())
            && let Some(expected) = method(&account.provider_id)
            && row.matches(account, &expected)
            && let Some(mut group) = validated(chunk)
        {
            if row.identity_version == 1 {
                group.linkable &= account.metadata_lifecycle() == "ready"
                    && row.fingerprint == account.identity_fingerprint;
            }
            groups.insert(row.account_id.clone(), group);
        }
    }
    groups
}

impl Store {
    pub async fn account_groups(
        &self,
        owner: &str,
        registry: &Registry,
        method: impl Fn(&str) -> Option<Method>,
    ) -> Result<BTreeMap<String, Group>> {
        let query=format!("{LINKS} AND EXISTS (SELECT 1 FROM provider_account_registries r
            WHERE r.owner_user_id=m.owner_user_id AND r.revision=$2 AND r.value=$3) ORDER BY m.account_id");
        // Compare the caller's snapshot to the persisted registry semantically:
        // legacy JSON may omit defaults or have a different field order.
        let raw: Option<String> = both!(self, db, {
            sql::query_scalar(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_optional(&db.pool)
            .await?
        });
        let Some(raw) = raw else {
            return Ok(BTreeMap::new());
        };
        if &serde_json::from_str::<Registry>(&raw)? != registry {
            return Ok(BTreeMap::new());
        }
        let rows: Vec<Link> = both!(self, db, {
            sql::query_as(&query)
                .bind(owner)
                .bind(registry.revision)
                .bind(raw)
                .fetch_all(&db.pool)
                .await?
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

    pub async fn backfill_account_groups(
        &self,
        owner: &str,
        method: impl Fn(&str) -> Option<Method>,
    ) -> Result<Report> {
        // Membership lives in one JSON document. Index it once by account ID
        // and restart at the first key if a writer inserted behind our cursor.
        'scan: for _ in 0..8 {
            let registry = self.provider_accounts(owner).await?;
            let accounts = members(&registry);
            let mut report = Report::default();
            let mut cursor = std::ops::Bound::Unbounded;
            loop {
                let batch = accounts
                    .range::<&str, _>((cursor, std::ops::Bound::Unbounded))
                    .take(100)
                    .collect::<Vec<_>>();
                if batch.is_empty() {
                    break;
                }
                for (id, account) in batch {
                    cursor = std::ops::Bound::Excluded(id);
                    let outcome = if let Some(a) = account
                        && let Some(expected) = method(&a.provider_id)
                    {
                        self.link_account(owner, registry.revision, a, &expected)
                            .await?
                    } else {
                        Outcome::Deferred
                    };
                    match outcome {
                        Outcome::Linked => report.linked += 1,
                        Outcome::Complete => report.complete += 1,
                        Outcome::Deferred => report.deferred += 1,
                        Outcome::Inconsistent => report.inconsistent += 1,
                        Outcome::Retry => continue 'scan,
                    }
                }
                tokio::task::yield_now().await;
            }
            if self.provider_accounts(owner).await? == registry {
                return Ok(report);
            }
        }
        anyhow::bail!("account registry changed during reconciliation")
    }

    async fn link_account(
        &self,
        owner: &str,
        revision: i64,
        account: &Account,
        method: &Method,
    ) -> Result<Outcome> {
        let (begin, lock) = match &self.backend {
            StorageBackend::Postgres(_) => (
                "BEGIN",
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1 AND revision=$2 FOR UPDATE",
            ),
            StorageBackend::Sqlite(_) => (
                "BEGIN IMMEDIATE",
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1 AND revision=$2",
            ),
        };
        let id = account.id.as_str();
        both!(self, db, {
            let mut tx = sql::labeled_begin(&db.pool, begin, "identities::link_account").await?;
            let raw: Option<String> = sql::query_scalar(lock)
                .bind(owner)
                .bind(revision)
                .fetch_optional(&mut *tx)
                .await?;
            let Some(raw) = raw else {
                return Ok(Outcome::Retry);
            };
            let registry: Registry = serde_json::from_str(&raw)?;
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

#[cfg(test)]
mod tests;
