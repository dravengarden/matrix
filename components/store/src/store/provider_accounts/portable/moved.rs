//! The lock of the owner's accounts around one write for a session of an actor.
use super::{
    Account, ProviderAccountId, Registry, Result, StorageBackend, Store, bail, ensure,
    promote_snapshot,
};
use crate::store::observed_sql as sql;

const ORIGIN: &str = "provider_accounts::portable::moved_session";

/// Who a moved session is, from the ledger. The main Store keeps all but the
/// generation as they were at the move, since an actor changes none of them.
#[derive(Clone, Copy, Debug)]
pub struct AccountUse<'a> {
    pub session: &'a str,
    pub owner_user: &'a str,
    pub account: &'a ProviderAccountId,
    pub machine: &'a str,
    pub provider: &'a str,
    /// The present one, which the main Store may not have.
    pub auth_generation: u64,
}

impl Store {
    /// Run `action` while the owner's account lock holds. The account is available and
    /// not blocked, `serves` accepts it, and it is that of the session. Turning it off,
    /// revoking it and storing a key take the same lock, so none of them ends meanwhile.
    ///
    /// The release and the generation are for `action` to check in the ledger, which it
    /// may read. It must not use the main Store: it would wait for this lock.
    ///
    /// A sign-in that is tied to one Machine is refused, whatever became of it.
    ///
    /// # Errors
    /// Before `action` runs, if anything of this does not hold. After it, if it fails or
    /// the transaction, which changes nothing, cannot be ended.
    pub async fn with_account_of_moved_session<T: Send, F>(
        &self,
        of: AccountUse<'_>,
        serves: impl Fn(&Account) -> bool + Send + Sync,
        action: impl FnOnce() -> F + Send,
    ) -> Result<T>
    where
        F: std::future::Future<Output = Result<T>> + Send,
    {
        ensure!(!of.account.is_default(), "named_account_required");
        ensure!(of.auth_generation > 0, "account_generation_required");
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("moved_sessions_need_sqlite");
        };
        // Before the transaction, and no hold changes until `action` is done.
        let holds = Some(self.decide_by_holds().await);
        let mut immediate = false;
        loop {
            let mut tx = if immediate {
                sql::immediate(&db.pool, ORIGIN).await?
            } else {
                sql::begin(&db.pool).await?
            };
            let account = admit(&mut tx, of, &serves).await?;
            observe_account_admitted!(holds, tx, of.account, &account.provider_id);
            if !immediate && !promote_snapshot(&mut tx, ORIGIN).await? {
                sql::rollback(tx).await?;
                immediate = true;
                continue;
            }
            let done = {
                let _timer = sqlite_observe::ActionTimer::start(&mut tx).await;
                action().await?
            };
            sql::commit(tx).await?;
            return Ok(done);
        }
    }
}

async fn admit(
    tx: &mut sqlx::SqliteConnection,
    of: AccountUse<'_>,
    serves: &(impl Fn(&Account) -> bool + Send + Sync),
) -> Result<Account> {
    let row: Option<(String, bool, bool)> = sql::query_as(
        "SELECT value,
            EXISTS(SELECT 1 FROM sessions WHERE id=$1
                AND COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END)=$2
                AND provider_account_id=$3 AND machine_id=$4 AND provider=$5),
            EXISTS(SELECT 1 FROM provider_login_operations WHERE owner_user_id=$2
                AND json_extract(value,'$.input.account_id')=$3
                AND json_extract(value,'$.input.machine_id')=$4
                AND CAST(json_extract(value,'$.native_generation') AS INTEGER)=$6)
         FROM provider_account_registries WHERE owner_user_id=$2",
    )
    .bind(of.session)
    .bind(of.owner_user)
    .bind(of.account.as_str())
    .bind(of.machine)
    .bind(of.provider)
    .bind(i64::try_from(of.auth_generation)?)
    .fetch_optional(&mut *tx)
    .await?;
    let (value, bound, native) = row.ok_or_else(|| anyhow::anyhow!("account_unavailable"))?;
    let registry: Registry = serde_json::from_str(&value)?;
    let account = registry
        .accounts
        .into_iter()
        .find(|it| it.id == *of.account && it.available() && serves(it))
        .ok_or_else(|| anyhow::anyhow!("account_unavailable"))?;
    ensure!(bound, "moved_session_binding_changed");
    ensure!(!native, "native_sign_in_refused");
    Ok(account)
}

#[cfg(test)]
mod tests;
