//! Only the registry half of child admission. The caller owns the hold
//! lock, admission guard and child counts. No reservation crosses stores.
use super::{Connection, Result, registry};
use crate::store::provider_accounts::{Registry, grants};
use rusqlite::OptionalExtension as _;

pub(super) struct Binding<'a> {
    pub owner: &'a str,
    pub account: &'a str,
    pub revision: i64,
    // Missing is unavailable, including a hold whose place is in doubt.
    pub hold_allows: Option<bool>,
}

fn checked(db: &Connection, owner: &str) -> Result<Option<Registry>> {
    let Some((revision, raw)) = registry(db, owner)? else {
        return Ok(None);
    };
    Ok(serde_json::from_str::<Registry>(&raw)
        .ok()
        .filter(|r| r.revision == revision))
}

impl Binding<'_> {
    pub(super) fn current(&self, db: &Connection) -> Result<bool> {
        Ok(self.hold_allows == Some(true) && self.available(db, true)?)
    }

    // Sign-in can repair an account under a hold. Only child admission
    // requires the hold and a current child binding.
    pub(super) fn login_available(&self, db: &Connection) -> Result<bool> {
        self.available(db, false)
    }

    fn available(&self, db: &Connection, child: bool) -> Result<bool> {
        let Some(row) = checked(db, self.owner)? else {
            return Ok(false);
        };
        let mut matches = row
            .accounts
            .iter()
            .filter(|a| a.id.as_str() == self.account);
        Ok(matches.next().is_some_and(|a| {
            a.available() && (!child || a.admits_binding(self.revision, row.revision))
        }) && matches.next().is_none())
    }
}

pub(super) fn grant_current(
    db: &Connection,
    owner: &str,
    receipt: &grants::Receipt,
) -> Result<bool> {
    Ok(checked(db, owner)?.is_some_and(|row| {
        row.revision == receipt.registry_revision
            && row.accounts.iter().any(|a| {
                a.id == receipt.account_id
                    && a.provider_id == receipt.provider_id
                    && a.available()
                    && a.identity_fingerprint.as_ref() == Some(&receipt.identity_fingerprint)
            })
    }))
}

pub(super) fn generation(
    db: &Connection,
    owner: &str,
    account: &str,
    machine: &str,
) -> Result<i64> {
    Ok(db
        .query_row(
            "SELECT generation FROM core_account_registry_provider_native_generations
        WHERE owner_user_id=? AND account_id=? AND machine_id=?",
            [owner, account, machine],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}
