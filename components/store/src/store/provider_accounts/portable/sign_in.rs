//! Account-vault credential commits in two owner-locked steps.
//!
//! 1. `mark_portable`: the account is available and serves the caller; a
//!    subscription login is still its own durable, uncancelled request,
//!    dispatched under the account's current admission to the Machine that
//!    is still enrolled; the caller's precheck admits the candidate. Only
//!    then is the identity bound (or matched) and the account marked for
//!    revocation wipes, and that commits on its own.
//! 2. The credential write runs under a fresh lock that rechecks the
//!    account, the bound identity and (for a login) the request, and the
//!    login's receipt records the committed vault generation.
//!
//! A vault credential therefore never exists without a durable revocation
//! mark, and a failed or rejected candidate never binds an identity.
use super::{Account, ProviderAccountId, Registry, Result, Store, bail, ensure};
use crate::provider_account::NativeIdentity;
use crate::store::{finish, observed_sql as sql, provider_accounts::writing};

/// The login a subscription sign-in commit belongs to.
#[derive(Clone, Copy, Debug)]
pub struct SignInLogin<'a> {
    pub request_id: &'a str,
    pub machine_id: &'a str,
}

/// Recheck the durable login a sign-in commit belongs to, under the owner
/// lock. With `revision`, also its dispatch under the current admission.
macro_rules! login_admitted {
    ($tx:expr, $revoked:literal, $owner:expr, $account:expr, $login:expr, $admission:expr) => {{
        let value: Option<String> = sql::query_scalar(
            "SELECT value FROM provider_login_operations WHERE owner_user_id=$1 AND request_id=$2",
        )
        .bind($owner)
        .bind($login.request_id)
        .fetch_optional(&mut *$tx)
        .await?;
        let receipt: super::super::logins::Receipt = serde_json::from_str(
            &value.ok_or_else(|| anyhow::anyhow!("login_operation_not_found"))?,
        )?;
        ensure!(
            &receipt.input.account_id == $account
                && receipt.input.machine_id == $login.machine_id
                && !receipt.cancel_requested
                && receipt.dispatch_rejection.is_none(),
            "authentication_request_unavailable"
        );
        let fingerprint = receipt
            .dispatch_recipient_fingerprint
            .clone()
            .ok_or_else(|| anyhow::anyhow!("login_enrollment_unknown"))?;
        let key: Option<Option<String>> = sql::query_scalar(concat!(
            "SELECT encryption_public_key FROM machines WHERE id=$1 AND ",
            $revoked,
            " IS NULL"
        ))
        .bind($login.machine_id)
        .fetch_optional(&mut *$tx)
        .await?;
        ensure!(
            key.flatten()
                .is_some_and(|key| crate::digest::hex_sha256(key.as_bytes()) == fingerprint),
            "machine_enrollment_changed"
        );
        if let Some(account) = $admission {
            let account: &Account = account;
            let revision = receipt
                .dispatch_registry_revision
                .ok_or_else(|| anyhow::anyhow!("login_admission_unknown"))?;
            ensure!(
                account
                    .admission_revision
                    .is_none_or(|admitted| admitted <= revision),
                "login_admission_revision_changed"
            );
        }
        receipt
    }};
}

/// Native promotion retains the original, bound login. Recheck it under
/// the same owner lock as the vault write, including a racing native logout
/// or replacement. The synthetic promotion receipt is not launch authority.
macro_rules! promotion_admitted {
    ($holds:expr, $tx:expr, $revoked:literal, $owner:expr, $account:expr, $source:expr, $current:expr, $registry:expr) => {{
        let source = $source;
        observe_account_admitted!($holds, $tx, $account, "antigravity");
        let profile = &source.profile;
        let login = SignInLogin { request_id: &profile.request_id, machine_id: &source.machine_id };
        let machine = sql::query(concat!("UPDATE machines SET encryption_public_key=encryption_public_key WHERE id=$1 AND ", $revoked, " IS NULL"))
            .bind(&source.machine_id).execute(&mut *$tx).await?;
        ensure!(machine.rows_affected() == 1, "machine_enrollment_changed");
        let receipt = login_admitted!($tx, $revoked, $owner, $account, &login, None::<&Account>);
        ensure!(
            profile.provider_id == "antigravity"
                && &profile.account_id == $account
                && receipt.provider_id == profile.provider_id
                && receipt.native_completion.as_ref() == Some(source)
                && receipt.native_generation == Some(profile.generation)
                && receipt.native_logout.is_none()
                && receipt.dispatch_recipient_fingerprint.as_ref() == Some(&source.recipient_fingerprint)
                && receipt.native_binding_revision.is_some_and(|revision| $current.admits_binding(revision, $registry.revision)),
            "native_promotion_profile_changed"
        );
        let latest: i64 = sql::query_scalar("SELECT generation FROM provider_native_generations WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3")
            .bind($owner).bind($account.as_str()).bind(&source.machine_id).fetch_one(&mut *$tx).await?;
        let values: Vec<String> = sql::query_scalar("SELECT value FROM provider_login_operations WHERE owner_user_id=$1")
            .bind($owner).fetch_all(&mut *$tx).await?;
        let receipts: Vec<super::super::logins::Receipt> = values.iter().map(|value| serde_json::from_str(value)).collect::<std::result::Result<_, _>>()?;
        let effective = super::super::logins::effective_generation(&receipts, $account, &source.machine_id, u64::try_from(latest)?);
        ensure!(effective == profile.generation, "native_generation_superseded");
    }};
}

impl Store {
    /// Step 1: admit, then bind `identity` and mark the account durably.
    /// Returns the account's highest native generation (the vault floor).
    pub(super) async fn mark_portable(
        &self,
        (owner, change): (&str, &writing::Change),
        account: &ProviderAccountId,
        identity: Option<&NativeIdentity>,
        serves: &(dyn Fn(&Account) -> bool + Sync),
        (login, source): (
            Option<&SignInLogin<'_>>,
            Option<&super::super::logins::NativeCompletion>,
        ),
        precheck: &mut (dyn FnMut() -> Result<()> + Send),
    ) -> Result<u64> {
        let holds = match source {
            Some(_) => Some(self.decide_by_holds().await),
            None => None,
        };
        Ok({
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            let locked = sqlite_observe::query_origin("provider_accounts::sign_in", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
            .bind(owner).execute(&mut *tx)).await?;
            ensure!(locked.rows_affected() == 1, "account_unavailable");
            let value: String = sql::query_scalar(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?;
            let mut registry: Registry = serde_json::from_str(&value)?;
            let index = registry
                .accounts
                .iter()
                .position(|a| &a.id == account && a.available() && serves(a))
                .ok_or_else(|| anyhow::anyhow!("account_unavailable"))?;
            let mut admitted = match login {
                Some(login) => Some(login_admitted!(
                    tx,
                    "revoked_at_ms",
                    owner,
                    account,
                    login,
                    Some(&registry.accounts[index])
                )),
                None => None,
            };
            // Even the durable revocation mark must not be set for an
            // unadmitted, superseded, or already completed native promotion.
            ensure!(
                admitted
                    .as_ref()
                    .is_some_and(super::super::logins::Receipt::is_native_promotion)
                    == source.is_some(),
                "native_promotion_receipt_changed"
            );
            if let Some(source) = source {
                ensure!(
                    admitted
                        .as_ref()
                        .is_some_and(|receipt| receipt.vault_generation.is_none()
                            && receipt.input.machine_id == source.machine_id),
                    "native_promotion_receipt_changed"
                );
                promotion_admitted!(
                    holds,
                    tx,
                    "revoked_at_ms",
                    owner,
                    account,
                    source,
                    registry.accounts[index],
                    registry
                );
            }
            precheck()?;
            let (revision, marked) = (
                registry.revision,
                registry.accounts[index].portable_credentials,
            );
            if let Some(identity) = identity {
                let provider_id = registry.accounts[index].provider_id.clone();
                registry
                    .apply(&super::super::Change::BindIdentity {
                        id: account.clone(),
                        provider_id,
                        identity: identity.clone(),
                    })
                    .map_err(|code| anyhow::anyhow!(code))?;
            }
            // This login's own first bind advanced the account's admission: a
            // retry of the same login stays admitted; nothing else moves.
            if let (Some(login), Some(receipt)) = (login, admitted.as_mut())
                && registry.revision != revision
            {
                receipt.dispatch_registry_revision = registry.accounts[index].admission_revision;
                sql::query("UPDATE provider_login_operations SET value=$1 WHERE owner_user_id=$2 AND request_id=$3")
                .bind(serde_json::to_string(&*receipt)?).bind(owner).bind(login.request_id).execute(&mut *tx).await?;
            }
            // Marking alone bumps no revision: no owner-visible field changes.
            registry.accounts[index].portable_credentials = true;
            if registry.revision != revision || !marked {
                sql::query("UPDATE provider_account_registries SET revision=$1,value=$2 WHERE owner_user_id=$3")
                .bind(registry.revision).bind(serde_json::to_string(&registry)?).bind(owner).execute(&mut *tx).await?;
            }
            let floor: Option<i64> = sql::query_scalar("SELECT MAX(generation) FROM provider_native_generations WHERE owner_user_id=$1 AND account_id=$2")
            .bind(owner).bind(account.as_str()).fetch_one(&mut *tx).await?;
            finish::commit(tx, change.clone()).await?;
            u64::try_from(floor.unwrap_or(0))?
        })
    }

    /// Commit one subscription sign-in: step 1, then `write(floor)` (the vault
    /// write, returning its generation) under a fresh lock that rechecks the
    /// account, its bound identity and the login, which then records the
    /// generation. `precheck` (step 1) admits the live candidate.
    pub async fn commit_subscription_sign_in<T: Send>(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        identity: &NativeIdentity,
        login: SignInLogin<'_>,
        precheck: impl FnOnce() -> Result<()> + Send,
        write: impl FnOnce(u64) -> Result<(T, u64)> + Send,
    ) -> Result<T> {
        self.commit_sign_in_with_source(owner, account, identity, (login, None), precheck, write)
            .await
    }

    /// The read-only Machine export was taken from `source`. Commit through
    /// the same sign-in journal as a new sign-in, without modifying that
    /// source receipt or its existing sessions.
    pub async fn commit_native_promotion<T: Send>(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        (login, source): (SignInLogin<'_>, &super::super::logins::NativeCompletion),
        precheck: impl FnOnce() -> Result<()> + Send,
        write: impl FnOnce(u64) -> Result<(T, u64)> + Send,
    ) -> Result<T> {
        self.commit_sign_in_with_source(
            owner,
            account,
            &source.profile.identity,
            (login, Some(source)),
            precheck,
            write,
        )
        .await
    }

    async fn commit_sign_in_with_source<T: Send>(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        identity: &NativeIdentity,
        login: (
            SignInLogin<'_>,
            Option<&super::super::logins::NativeCompletion>,
        ),
        precheck: impl FnOnce() -> Result<()> + Send,
        write: impl FnOnce(u64) -> Result<(T, u64)> + Send,
    ) -> Result<T> {
        let mut precheck = Some(precheck);
        let mut run_precheck = || precheck.take().expect("precheck invoked once")();
        let mut write = Some(write);
        let mut out: Option<T> = None;
        let mut run_write = |floor| {
            let (result, generation) = write.take().expect("write invoked once")(floor)?;
            out = Some(result);
            Ok(generation)
        };
        self.commit_subscription_sign_in_inner(
            owner,
            account,
            identity,
            login,
            &mut run_precheck,
            &mut run_write,
        )
        .await?;
        Ok(out.expect("commit_subscription_sign_in produced output"))
    }

    async fn commit_subscription_sign_in_inner(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        identity: &NativeIdentity,
        (login, source): (
            SignInLogin<'_>,
            Option<&super::super::logins::NativeCompletion>,
        ),
        precheck: &mut (dyn FnMut() -> Result<()> + Send),
        write: &mut (dyn FnMut(u64) -> Result<u64> + Send),
    ) -> Result<()> {
        let serves = |_: &Account| true;
        let change = self.moved.account_writes.change(owner).await;
        let floor = self
            .mark_portable(
                (owner, &change),
                account,
                Some(identity),
                &serves,
                (Some(&login), source),
                precheck,
            )
            .await?;
        let holds = match source {
            Some(_) => Some(self.decide_by_holds().await),
            None => None,
        };
        {
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            let locked = sqlite_observe::query_origin("provider_accounts::sign_in", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
            .bind(owner).execute(&mut *tx)).await?;
            ensure!(locked.rows_affected() == 1, "account_unavailable");
            let value: String = sql::query_scalar(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?;
            let registry: Registry = serde_json::from_str(&value)?;
            let current = registry
                .accounts
                .iter()
                .find(|a| &a.id == account && a.available())
                .ok_or_else(|| anyhow::anyhow!("account_unavailable"))?;
            let fingerprint = identity
                .fingerprint(&current.provider_id)
                .map_err(|code| anyhow::anyhow!(code))?;
            ensure!(
                current.portable_credentials
                    && current.identity_fingerprint.as_ref() == Some(&fingerprint),
                "native_identity_mismatch"
            );
            let mut receipt = login_admitted!(
                tx,
                "revoked_at_ms",
                owner,
                account,
                login,
                source.map(|_| current)
            );
            ensure!(
                receipt.is_native_promotion() == source.is_some(),
                "native_promotion_receipt_changed"
            );
            let floor = if let Some(source) = source {
                ensure!(
                    receipt.vault_generation.is_none()
                        && receipt.input.machine_id == source.machine_id,
                    "native_promotion_receipt_changed"
                );
                promotion_admitted!(
                    holds,
                    tx,
                    "revoked_at_ms",
                    owner,
                    account,
                    source,
                    current,
                    registry
                );
                let latest: Option<i64> = sql::query_scalar("SELECT MAX(generation) FROM provider_native_generations WHERE owner_user_id=$1 AND account_id=$2")
                .bind(owner).bind(account.as_str()).fetch_one(&mut *tx).await?;
                floor.max(u64::try_from(latest.unwrap_or(0))?)
            } else {
                floor
            };
            let generation = write(floor)?;
            receipt.vault_generation = Some(generation);
            sql::query("UPDATE provider_login_operations SET value=$1 WHERE owner_user_id=$2 AND request_id=$3")
            .bind(serde_json::to_string(&receipt)?).bind(owner).bind(login.request_id).execute(&mut *tx).await?;
            finish::commit(tx, change).await?;
        };
        Ok(())
    }
}
