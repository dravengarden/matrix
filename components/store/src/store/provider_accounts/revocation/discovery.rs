//! Bounded recovery discovery, not authorization to perform cleanup.
use crate::store::Store;
use crate::store::observed_sql as sql;
use crate::store::provider_accounts::{Receipt, Registry};
use anyhow::Result;

#[derive(Debug)]
pub enum LookupError {
    AccountNotFound,
    AmbiguousPlan,
    ScopeMismatch,
}

impl LookupError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::AccountNotFound => "account_not_found",
            Self::AmbiguousPlan => "revocation_plan_ambiguous",
            Self::ScopeMismatch => "revocation_scope_mismatch",
        }
    }
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.code())
    }
}
impl std::error::Error for LookupError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub owner: String,
    pub operation: String,
}

pub struct Page {
    pub operations: Vec<Cursor>,
    /// Advance across examined rows, including historical/inactive operations.
    pub next: Option<Cursor>,
}

/// A newer release can have written a plan or a registry that this one cannot read. Only its
/// revocations stop; the account stays off.
fn readable<T: serde::de::DeserializeOwned>(
    owner: &str,
    operation: Option<&str>,
    value: &[u8],
) -> Option<T> {
    serde_json::from_slice(value)
        .inspect_err(|error| {
            tracing::error!(owner, operation, %error, "an account revocation cannot be read");
        })
        .ok()
}

impl Store {
    /// Owner-scoped lookup for a different tab/device resuming the same cleanup.
    /// Reject ambiguous historical plans instead of choosing another operation.
    pub async fn provider_account_revocation(
        &self,
        owner: &str,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Result<Option<(String, Receipt)>> {
        if !self
            .provider_accounts(owner)
            .await?
            .accounts
            .iter()
            .any(|a| &a.id == account)
        {
            return Err(LookupError::AccountNotFound.into());
        }
        let mut rows = sql::query_as::<_, (String, String)>("SELECT operation_id,result FROM provider_account_operations WHERE owner_user_id=$1 AND \
            CASE WHEN json_valid(result) THEN json_extract(result, '$.account_id')=$2 AND \
            COALESCE(json_type(result, '$.revocation'), 'null') <> 'null' ELSE FALSE END \
            ORDER BY operation_id LIMIT 2")
            .bind(owner).bind(account.as_str()).fetch_all(&self.sqlite().pool).await?;
        if rows.len() > 1 {
            return Err(LookupError::AmbiguousPlan.into());
        }
        rows.pop()
            .map(|(operation, value)| {
                let receipt: Receipt = serde_json::from_str(&value)?;
                if &receipt.account_id != account || receipt.revocation.is_none() {
                    return Err(LookupError::ScopeMismatch.into());
                }
                Ok((operation, receipt))
            })
            .transpose()
    }

    /// Accounts whose permanent revocation finished locally. Display only:
    /// the registry fence stays, and this is never upstream logout evidence.
    pub async fn completed_provider_account_revocations(
        &self,
        owner: &str,
    ) -> Result<Vec<crate::provider_account::ProviderAccountId>> {
        let rows = sql::query_scalar::<_, Vec<u8>>("SELECT CAST(result AS BLOB) FROM provider_account_operations WHERE owner_user_id=$1 AND \
            COALESCE(CASE WHEN json_valid(result) THEN json_type(result, '$.revocation') ELSE 'unreadable' END, 'null') <> 'null'")
        .bind(owner)
        .fetch_all(&self.sqlite().pool)
        .await?;
        let mut accounts = Vec::new();
        for row in rows {
            let Some(receipt) = readable::<Receipt>(owner, None, &row) else {
                continue;
            };
            if receipt.revocation.is_some()
                && receipt.revocation_completed
                && !accounts.contains(&receipt.account_id)
            {
                accounts.push(receipt.account_id);
            }
        }
        Ok(accounts)
    }

    /// Scan at most 32 journal rows per page. Replay locators carry no vault,
    /// process-exit or remote-dispatch authority. Each stage rechecks admission.
    pub async fn provider_account_revocations(&self, after: Option<&Cursor>) -> Result<Page> {
        let owner = after.map_or("", |cursor| cursor.owner.as_str());
        let operation = after.map_or("", |cursor| cursor.operation.as_str());
        let rows = sql::query_as::<_, (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)>("SELECT CAST(o.owner_user_id AS BLOB),CAST(o.operation_id AS BLOB),CAST(o.result AS BLOB),CAST(r.value AS BLOB) FROM provider_account_operations o \
            JOIN provider_account_registries r ON r.owner_user_id=o.owner_user_id WHERE \
            COALESCE(CASE WHEN json_valid(o.result) THEN json_type(o.result, '$.revocation') ELSE 'unreadable' END, 'null') <> 'null' \
            AND (o.owner_user_id > $1 OR (o.owner_user_id=$1 AND o.operation_id > $2)) \
            ORDER BY o.owner_user_id,o.operation_id LIMIT 33")
            .bind(owner).bind(operation).fetch_all(&self.sqlite().pool).await?;
        let more = rows.len() > 32;
        let mut operations = Vec::new();
        let mut last = None;
        let mut unnamed = 0;
        for (owner, operation, receipt, registry) in rows.into_iter().take(32) {
            // The next page can begin with this row again, but after the last named one.
            let (Ok(owner), Ok(operation)) =
                (String::from_utf8(owner), String::from_utf8(operation))
            else {
                unnamed += 1;
                continue;
            };
            let receipt = readable::<Receipt>(&owner, Some(&operation), &receipt);
            let registry = readable::<Registry>(&owner, Some(&operation), &registry);
            let cursor = Cursor { owner, operation };
            let (Some(receipt), Some(registry)) = (receipt, registry) else {
                last = Some(cursor);
                continue;
            };
            if receipt.revocation.is_some()
                && !receipt.revocation_completed
                && registry.accounts.iter().any(|account| {
                    account.id == receipt.account_id && account.revoking && !account.enabled
                })
            {
                operations.push(cursor.clone());
            }
            last = Some(cursor);
        }
        if unnamed > 0 {
            let stopped = more && last.is_none();
            tracing::error!(
                unnamed,
                stopped,
                "account revocations without a readable name; when stopped, none after them is recovered"
            );
        }
        Ok(Page {
            operations,
            next: if more { last } else { None },
        })
    }
}
