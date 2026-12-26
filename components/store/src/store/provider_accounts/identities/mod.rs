//! Optional enrichment only. Registry membership and signed methods remain authoritative.
use super::{Account, Registry, StorageBackend, Store, sql};
use crate::model::short_id::{TIER_M, is_prefixed_crockford};
use anyhow::Result;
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
pub(in crate::store) mod rows;
pub use overlay::IdentityChange;
pub(super) use rows::detach_revoked;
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
}

#[cfg(test)]
mod tests;
