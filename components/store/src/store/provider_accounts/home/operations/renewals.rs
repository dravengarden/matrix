//! One named login's observations. Use the caller's guarded transaction for
//! both the binding watermark and the login receipt it belongs to.
use super::{Connection, Result, Tx, capacity, ensure, invalid, params};
use crate::store::provider_accounts::{
    ProviderAccountId,
    logins::{NativeLoginFinalizationState, NativeLoginRenewal, Receipt},
};
use rusqlite::OptionalExtension as _;

pub(super) struct Login<'a> {
    pub owner: &'a str,
    pub account: &'a ProviderAccountId,
    pub machine: &'a str,
}

impl Login<'_> {
    fn scope(&self) -> Result<[&str; 3]> {
        ensure!(
            !self.account.is_default() && !self.owner.is_empty() && !self.machine.is_empty(),
            "invalid login scope"
        );
        Ok([self.owner, self.account.as_str(), self.machine])
    }

    pub(super) fn renewal(&self, db: &Connection) -> Result<Option<NativeLoginRenewal>> {
        let row = db.query_row(
            "SELECT generation,request_id,reason,observed_at_ms,active,cleared_at_ms,superseded_by_generation
             FROM core_account_registry_provider_native_login_renewals
             WHERE owner_user_id=? AND account_id=? AND machine_id=? AND active<>0",
            self.scope()?,
            |r| {
                let value = NativeLoginRenewal {
                    generation: r.get(0)?,
                    request_id: r.get(1)?,
                    reason: r.get(2)?,
                    observed_at_ms: r.get(3)?,
                };
                Ok((value, r.get::<_, i64>(4)?, r.get::<_, u64>(5)?, r.get::<_, u64>(6)?))
            },
        ).optional()?;
        let Some((value, active, cleared, superseded)) = row else {
            return Ok(None);
        };
        ensure!(
            active == 1
                && value.generation > 0
                && value.generation >= superseded
                && u64::try_from(value.observed_at_ms)? > cleared
                && !value.request_id.is_empty()
                && !value.reason.is_empty(),
            "invalid renewal"
        );
        Ok(Some(value))
    }

    fn current(&self, db: &Connection, value: &NativeLoginRenewal) -> Result<bool> {
        let latest = capacity::generation(db, self.owner, self.account.as_str(), self.machine)?;
        if i64::try_from(value.generation)? > latest {
            return Ok(false);
        }
        let mut query = db.prepare(
            "SELECT request_id,value FROM core_account_registry_provider_login_operations
             WHERE owner_user_id=?",
        )?;
        let mut rows = query.query([self.owner])?;
        let mut found = false;
        while let Some(row) = rows.next()? {
            let receipt: Receipt = serde_json::from_str(&row.get::<_, String>(1)?)
                .map_err(|e| invalid("login", &e))?;
            ensure!(
                receipt.request_id == row.get::<_, String>(0)?,
                "inconsistent login"
            );
            if receipt.input.account_id != *self.account
                || receipt.input.machine_id != self.machine
                || receipt.cancel_requested
                || receipt.dispatch_rejection.is_some()
                || receipt.native_logout.is_some()
                || receipt.native_binding_revision.is_none()
            {
                continue;
            }
            let Some(done) = receipt.native_completion else {
                continue;
            };
            let profile = done.profile;
            ensure!(
                done.machine_id == self.machine
                    && profile.account_id == *self.account
                    && profile.request_id == receipt.request_id
                    && Some(profile.generation) == receipt.native_generation
                    && profile.provider_id == receipt.provider_id
                    && !done.recipient_fingerprint.is_empty()
                    && receipt
                        .dispatch_recipient_fingerprint
                        .as_ref()
                        .is_none_or(|r| r == &done.recipient_fingerprint)
                    && profile.method == receipt.input.method
                    && profile.provider_version == receipt.input.provider_version
                    && profile.generation_digest == receipt.input.generation_digest,
                "inconsistent login completion"
            );
            if profile.generation > value.generation {
                return Ok(false);
            }
            if profile.generation == value.generation {
                if found || receipt.request_id != value.request_id {
                    return Ok(false);
                }
                found = true;
            }
        }
        Ok(found)
    }

    pub(super) fn record(&self, tx: &Tx<'_>, value: &NativeLoginRenewal) -> Result<bool> {
        let [owner, account, machine] = self.scope()?;
        ensure!(
            value.generation > 0
                && value.observed_at_ms > 0
                && !value.request_id.is_empty()
                && !value.reason.is_empty(),
            "invalid renewal observation"
        );
        if !(capacity::Binding {
            owner,
            account,
            revision: 0,
            hold_allows: None,
        })
        .login_available(tx)?
            || !self.current(tx, value)?
        {
            return Ok(false);
        }
        Ok(tx.execute("INSERT INTO core_account_registry_provider_native_login_renewals
            (owner_user_id,account_id,machine_id,generation,request_id,reason,observed_at_ms,active)
            VALUES(?,?,?,?,?,?,?,1) ON CONFLICT(owner_user_id,account_id,machine_id) DO UPDATE SET
            request_id=excluded.request_id,reason=excluded.reason,observed_at_ms=excluded.observed_at_ms,
            cleared_at_ms=CASE WHEN generation<excluded.generation THEN 0 ELSE cleared_at_ms END,
            generation=excluded.generation,active=1
            WHERE max(superseded_by_generation,finalized_generation)<=excluded.generation
            AND (generation<excluded.generation OR (generation=excluded.generation
              AND max(observed_at_ms,cleared_at_ms)<excluded.observed_at_ms))",
            params![owner,account,machine,value.generation,value.request_id,value.reason,value.observed_at_ms])?==1)
    }

    pub(super) fn clear(&self, tx: &Tx<'_>, generation: u64, started: i64) -> Result<bool> {
        let [owner, account, machine] = self.scope()?;
        ensure!(
            generation > 0
                && started > 0
                && i64::try_from(generation)? <= capacity::generation(tx, owner, account, machine)?,
            "invalid renewal check"
        );
        Ok(tx.execute(
            "UPDATE core_account_registry_provider_native_login_renewals SET active=0,
            cleared_at_ms=CASE WHEN generation=?4 THEN max(cleared_at_ms,?5) ELSE cleared_at_ms END
            WHERE owner_user_id=?1 AND account_id=?2 AND machine_id=?3 AND active=1
            AND (generation<?4 OR (generation=?4 AND observed_at_ms<?5))",
            params![owner, account, machine, generation, started],
        )? == 1)
    }

    // Binding supersedes the prior advisory immediately. Finalization is a
    // distinct step and can arrive out of order after a restart.
    pub(super) fn advance(&self, tx: &Tx<'_>, generation: u64, finalized: bool) -> Result<()> {
        let [owner, account, machine] = self.scope()?;
        ensure!(
            generation > 0
                && i64::try_from(generation)? <= capacity::generation(tx, owner, account, machine)?,
            "unknown login generation"
        );
        tx.execute("INSERT INTO core_account_registry_provider_native_login_renewals
            (owner_user_id,account_id,machine_id,generation,request_id,reason,observed_at_ms,active,superseded_by_generation,finalized_generation)
            VALUES(?,?,?,0,'','',0,0,?,?) ON CONFLICT(owner_user_id,account_id,machine_id) DO UPDATE SET
            active=CASE WHEN generation<excluded.superseded_by_generation THEN 0 ELSE active END,
            superseded_by_generation=max(superseded_by_generation,excluded.superseded_by_generation),
            finalized_generation=max(finalized_generation,excluded.finalized_generation)",
            params![owner,account,machine,generation,if finalized {generation}else{0}])?;
        Ok(())
    }

    pub(super) fn finalization(
        &self,
        db: &Connection,
        generation: u64,
    ) -> Result<NativeLoginFinalizationState> {
        ensure!(generation > 0, "invalid login generation");
        let (old, done) = db.query_row(
            "SELECT generation,finalized_generation FROM core_account_registry_provider_native_login_renewals
             WHERE owner_user_id=? AND account_id=? AND machine_id=?",
            self.scope()?,
            |r| Ok((r.get::<_,u64>(0)?, r.get::<_,u64>(1)?)),
        ).optional()?.unwrap_or_default();
        Ok(NativeLoginFinalizationState {
            needs_finalization: done < generation,
            had_superseded_renewal: old > 0 && old < generation,
        })
    }
}
