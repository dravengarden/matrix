//! Bounded owner/account discovery of the effective native login on each Machine.
use super::{ProviderAccountId, Receipt, Result, Store};
use crate::store::observed_sql as sql;
use anyhow::ensure;

impl Store {
    pub async fn native_login_receipts(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        after_machine: &str,
        limit: u32,
    ) -> Result<Vec<Receipt>> {
        ensure!((1..=51).contains(&limit), "invalid_limit");
        let rows = sql::query_as::<_, (String, i64, String)>(
            "SELECT g.machine_id,g.generation,l.value FROM provider_native_generations g \
            JOIN provider_login_operations l ON l.owner_user_id=g.owner_user_id AND \
            json_extract(l.value,'$.input.account_id')=g.account_id AND \
            json_extract(l.value,'$.input.machine_id')=g.machine_id AND \
            CAST(json_extract(l.value,'$.native_generation') AS TEXT)\
            =CAST(g.generation AS TEXT) \
            WHERE g.owner_user_id=$1 AND g.account_id=$2 AND g.machine_id COLLATE BINARY\
            >$3 ORDER BY g.machine_id COLLATE BINARY LIMIT $4",
        )
        .bind(owner)
        .bind(account.as_str())
        .bind(after_machine)
        .bind(i64::from(limit))
        .fetch_all(&self.sqlite().pool)
        .await?;
        let mut seen = std::collections::BTreeSet::new();
        let latest = rows
            .into_iter()
            .map(|(machine, generation, value)| {
                let receipt: Receipt = serde_json::from_str(&value)?;
                ensure!(
                    seen.insert(machine.clone())
                        && &receipt.input.account_id == account
                        && receipt.input.machine_id == machine
                        && receipt.native_generation == Some(u64::try_from(generation)?),
                    "native_login_scope_mismatch"
                );
                Ok(receipt)
            })
            .collect::<Result<Vec<_>>>()?;
        if !latest.iter().any(super::native_selection::abandoned) {
            return Ok(latest);
        }
        // Show the login that actually admits sessions: an abandoned newer
        // attempt never replaces the previous working one in this list.
        let receipts = self.owner_login_receipts(owner).await?;
        Ok(latest
            .into_iter()
            .map(|receipt| {
                let Some(generation) = receipt
                    .native_generation
                    .filter(|_| super::native_selection::abandoned(&receipt))
                else {
                    return receipt;
                };
                let machine = &receipt.input.machine_id;
                let effective = super::native_selection::effective_generation(
                    &receipts, account, machine, generation,
                );
                receipts
                    .iter()
                    .find(|candidate| {
                        &candidate.input.account_id == account
                            && &candidate.input.machine_id == machine
                            && candidate.native_generation == Some(effective)
                            && !super::native_selection::abandoned(candidate)
                    })
                    .cloned()
                    .unwrap_or(receipt)
            })
            .collect())
    }
}
