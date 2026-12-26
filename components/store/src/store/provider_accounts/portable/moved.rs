//! The accounts of the owner, unchanged during one write for a session of an actor.
use super::{Account, ProviderAccountId, Registry, Result, StorageBackend, Store, bail, ensure};
use crate::provider_account::supports_account_controls as can_be_held;
use crate::store::observed_sql as sql;
pub use crate::store::provider_accounts::writing::Unchanged;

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
    /// Run `action` while no account of the owner changes and no key is stored for one, see [`super::super::writing`]. The account is available, `serves`
    /// accepts it, and it is that of the session. This is read before `action`, which holds
    /// no transaction and so stops nobody else, however long it takes.
    ///
    /// When such a change has waited for a second, `action` is dropped where it is. Its
    /// caller has to know what that leaves behind. Before `action` begins something that
    /// cannot be taken back it asks [`Unchanged`], since it may run on past that second.
    ///
    /// The other rows need no lock. Only an advance of the agent changes the account of a
    /// session, and that one refuses a session that has moved. A sign-in whose operation
    /// is written later cannot be the one that the worker was started with.
    ///
    /// The release and the generation are for `action` to check in the ledger. Refused are
    /// a sign-in that is tied to one Machine, whatever became of it, and a Provider whose
    /// accounts can be held, because nothing here waits for a hold.
    ///
    /// # Errors
    /// Before `action` runs, if anything of this does not hold. After it, if it fails or
    /// was dropped.
    pub async fn with_account_of_moved_session<T: Send, F>(
        &self,
        of: AccountUse<'_>,
        serves: impl Fn(&Account) -> bool + Send + Sync,
        action: impl FnOnce(Unchanged) -> F + Send,
    ) -> Result<T>
    where
        F: std::future::Future<Output = Result<T>> + Send,
    {
        ensure!(!of.account.is_default(), "named_account_required");
        ensure!(of.auth_generation > 0, "account_generation_required");
        ensure!(!can_be_held(of.provider), "account_holds_unsupported");
        let (serves, StorageBackend::Sqlite(db)) = (&serves, &self.backend) else {
            bail!("moved_sessions_need_sqlite");
        };
        let work = |unchanged| async move {
            let account = {
                let mut db = db.pool.acquire().await?;
                admit(&mut db, of, serves).await?
            };
            ensure!(
                !can_be_held(&account.provider_id),
                "account_holds_unsupported"
            );
            action(unchanged).await
        };
        (self.moved.account_writes)
            .unchanged(of.owner_user, work)
            .await
    }
}

async fn admit(
    db: &mut sqlx::SqliteConnection,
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
    .fetch_optional(db)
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
