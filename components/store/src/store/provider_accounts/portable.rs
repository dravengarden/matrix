//! Named portable accounts (a Service-held API key at account scope): the
//! owner-locked admission shared with every account writer, and durable
//! revocation evidence for the account vault and each Machine replica.
use super::{Account, Receipt, Registry};
use crate::provider_account::ProviderAccountId;
use crate::store::observed_sql as sql;
use crate::store::{StorageBackend, Store};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

const LOCK_OWNER: &str =
    "UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1";

/// Promote a WAL snapshot only at the action boundary. A zero-row
/// statement obtains the writer reservation without changing a row or
/// firing update triggers. SQLite refuses stale snapshots. On contention
/// retry once with BEGIN IMMEDIATE, before invoking any user action.
pub(super) async fn promote_snapshot(
    tx: &mut sqlx::SqliteConnection,
    origin: &'static str,
) -> Result<bool> {
    match sqlite_observe::query_origin(
        origin,
        sql::query("UPDATE provider_account_registries SET revision=revision WHERE 0").execute(tx),
    )
    .await
    {
        Ok(_) => Ok(true),
        Err(error)
            if matches!(
                error
                    .as_database_error()
                    .and_then(sqlx::error::DatabaseError::code)
                    .as_deref(),
                Some("5" | "517")
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

// Measure the non-SQL action only on the observed backend.
macro_rules! run_observed_action {
    (sqlite, $tx:ident, $action:ident) => {{
        let _timer = sqlite_observe::ActionTimer::start(&mut $tx).await;
        $action().await
    }};
    (pg, $tx:ident, $action:ident) => {
        $action().await
    };
}

async fn sqlite_existing(
    pool: &sqlx::SqlitePool,
    meta: &crate::model::SessionMeta,
    owner: &str,
    origin: &'static str,
    // None: the account must be off.
    serves: Option<&(dyn Fn(&Account) -> bool + Sync)>,
    action: BoxedAsyncAction<'_>,
) -> Result<()> {
    let mut retry = false;
    loop {
        let mut tx = if retry {
            sql::immediate(pool, origin).await?
        } else {
            sql::begin(pool).await?
        };
        let row:Option<(String,bool)>=sql::query_as(
            "SELECT value, EXISTS(SELECT 1 FROM sessions WHERE id=$1 AND COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END)=$2 AND provider_account_id=$3 AND machine_id=$4 AND provider=$5 AND provider_version=$6 AND provider_generation_digest=$7 AND provider_auth_generation=$8) FROM provider_account_registries WHERE owner_user_id=$2"
        ).bind(&meta.id).bind(owner).bind(meta.provider_account_id.as_str()).bind(&meta.machine_id)
        .bind(&meta.provider).bind(&meta.provider_version).bind(&meta.provider_generation_digest)
        .bind(meta.provider_auth_generation.map(i64::try_from).transpose()?).fetch_optional(&mut *tx).await?;
        let (value, bound) = row.ok_or_else(|| anyhow::anyhow!("account_unavailable"))?;
        let registry: Registry = serde_json::from_str(&value)?;
        match serves {
            Some(serves) => ensure!(
                registry
                    .accounts
                    .iter()
                    .any(|a| a.id == meta.provider_account_id && a.available() && serves(a)),
                "account_unavailable"
            ),
            None => ensure!(
                is_off(&registry, &meta.provider_account_id),
                "account_available"
            ),
        }
        ensure!(bound, "portable_session_binding_changed");
        if !retry && !promote_snapshot(&mut tx, origin).await? {
            sql::rollback(tx).await?;
            retry = true;
            continue;
        }
        run_observed_action!(sqlite, tx, action)?;
        sql::commit(tx).await?;
        return Ok(());
    }
}

/// Whether `account` is disabled, being revoked or gone.
fn is_off(registry: &Registry, account: &ProviderAccountId) -> bool {
    !(registry.accounts.iter()).any(|a| &a.id == account && a.available())
}

/// Lock the owner and load a portable revocation still in progress.
macro_rules! locked_revocation { ($tx:expr, $owner:expr, $operation:expr) => {{
    let locked = sqlite_observe::query_origin("provider_accounts::portable::revocation", sql::query(LOCK_OWNER)
        .bind($owner).execute(&mut *$tx)).await?;
    ensure!(locked.rows_affected() == 1, "account_unavailable");
    let value: String = sql::query_scalar("SELECT result FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
        .bind($owner).bind($operation).fetch_one(&mut *$tx).await?;
    let receipt: Receipt = serde_json::from_str(&value)?;
    ensure!(!receipt.account_id.is_default() && !receipt.revocation_completed
        && receipt.revocation.as_ref().is_some_and(|plan| plan.portable_credentials), "portable_revocation_scope_mismatch");
    ensure!(receipt.revocation.as_ref().is_some_and(|plan| !plan.has_unknown_agents()), "session_agents_unknown");
    let value: String = sql::query_scalar("SELECT value FROM provider_account_registries WHERE owner_user_id=$1")
        .bind($owner).fetch_one(&mut *$tx).await?;
    let registry: Registry = serde_json::from_str(&value)?;
    ensure!(registry.accounts.iter().any(|account| account.id == receipt.account_id && account.revoking && !account.enabled),
        "account_not_revoking");
    receipt
}}; }

// Both backends preserve the registration's creation stamp; only their
// timestamp column and conversion differ.
macro_rules! insert_portable_session {
    ($tx:ident, $m:ident, $created_column:literal, $created_expr:literal, $mirror:path) => {{
        sql::query(concat!("INSERT INTO sessions(id,provider,provider_version,provider_generation_digest,provider_auth_generation,provider_behavior,machine_id,workspace_id,workspace_name,workspace_source_path,cwd,title,origin,status,next_seq,system,owner_user_id,execution_binding,provider_account_id,", $created_column, ",required_policy_schema) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,0,$15,$16,$17,$18,", $created_expr, ",(SELECT required_policy_schema FROM session_policy_intents WHERE session_id=$1))"))
            .bind(&$m.id).bind(&$m.provider).bind(&$m.provider_version).bind(&$m.provider_generation_digest)
            .bind($m.provider_auth_generation.map(i64::try_from).transpose()?)
            .bind($m.provider_behavior.as_ref().map(serde_json::to_value).transpose()?)
            .bind(&$m.machine_id).bind($m.workspace_id.as_deref()).bind($m.workspace_name.as_deref())
            .bind($m.workspace_source_path.as_deref()).bind(&$m.cwd).bind(crate::store::strip_nul_str(&$m.title))
            .bind(crate::store::origin_to_str($m.origin)).bind(crate::store::status_to_str($m.status))
            .bind($m.system).bind(crate::store::session_metadata::session_owner_fk($m.owner_user_id.as_deref()))
            .bind($m.execution_binding.as_ref().map(crate::execution_environment::ExecutionBinding::record))
            .bind($m.provider_account_id.as_str()).bind($m.created_at_ms).execute(&mut *$tx).await?;
        $mirror(&mut $tx, &$m.id).await?;
    }};
}

/// The durable kill switch, on the owner's transaction. A second connection to the
/// main Store could deadlock on SQLite. `$holds` is from `decide_by_holds`, before the
/// transaction, and lives until its commit.
macro_rules! observe_account_admitted {
    ($holds:expr, $tx:expr, $account:expr, $provider:expr) => {{
        let provider = $provider;
        if crate::provider_account::supports_account_controls(provider) {
            let Some(Ok(holds)) = &$holds else {
                bail!("unavailable")
            };
            ensure!(
                !holds.hold(&mut *$tx, $account.as_str()).await?.blocked()?,
                if provider == "antigravity" {
                    "antigravity_account_blocked"
                } else {
                    "account_blocked"
                }
            );
        }
    }};
}

/// A Machine enrolled when the account vault was wiped. It may hold a replica.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub machine_id: String,
    pub recipient_fingerprint: String,
}

/// The account vault's wipe generation (0: it never held a key) and the
/// Machines that must acknowledge it. No Apply can be sealed afterwards.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocalWipe {
    pub generation: u64,
    pub machines: Vec<Target>,
}

/// Authenticated Machine acknowledgement of the vault's wipe generation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RemoteWipe {
    pub machine_id: String,
    pub recipient_fingerprint: String,
    pub generation: u64,
}

/// What one admission holds the owner's account lock for.
pub enum Use<'a> {
    /// A key commit: marks the account before its vault first holds a key.
    Commit,
    /// A subscription credential commit (sign-in or native migration): marks
    /// the account like `Commit` and binds the verified identity first. A
    /// different identity than the bound one is refused.
    SignIn(&'a crate::provider_account::NativeIdentity),
    /// Persist a new session row before it is projected or launched.
    Insert(&'a crate::model::SessionMeta),
    /// Persist a new session row with atomic experiment enrollment before publication.
    InsertWithEnrollment(
        &'a crate::model::SessionMeta,
        &'a crate::store::experiments::SessionEnrollmentInput,
        &'a mut Vec<crate::store::experiments::SessionExperimentAssignmentRecord>,
    ),
    /// Lock an exact persisted binding for a bounded write or projection.
    Existing(&'a crate::model::SessionMeta),
    /// The same binding while the account is off, to record what a turn of it still
    /// reports. It says nothing about a credential and is never enough to send.
    Off(&'a crate::model::SessionMeta),
    /// Admit one bounded usage query or reset dispatch: the account stays
    /// available and unrevoked until the dispatch is enqueued.
    Observe,
}

/// Fixed diagnostic call-site classes. These do not participate in admission.
#[derive(Clone, Copy)]
pub enum PortableCall {
    Vault,
    Refresh,
    Registration,
    Release,
    EventObservation,
    EventProjection,
    WorkerSnapshot,
    Command,
    Usage,
    Other,
}

impl PortableCall {
    fn origin(self, usage: &Use<'_>) -> &'static str {
        match (self, usage) {
            (Self::Vault, Use::Commit) => "provider_accounts::portable::vault_commit",
            (Self::Vault, Use::SignIn(_)) => "provider_accounts::portable::vault_sign_in",
            (Self::Refresh, Use::SignIn(_)) => "provider_accounts::portable::refresh_sign_in",
            (Self::Refresh, _) => "provider_accounts::portable::refresh",
            (Self::Registration, Use::Insert(_) | Use::InsertWithEnrollment(..)) => {
                "provider_accounts::portable::register_insert"
            }
            (Self::Registration, _) => "provider_accounts::portable::register_projection",
            (Self::Release, _) => "provider_accounts::portable::release",
            (Self::EventObservation, _) => "provider_accounts::portable::event_observation",
            (Self::EventProjection, _) => "provider_accounts::portable::event_projection",
            (Self::WorkerSnapshot, _) => "provider_accounts::portable::worker_snapshot",
            (Self::Command, _) => "provider_accounts::portable::command",
            (Self::Usage, _) => "provider_accounts::portable::usage_dispatch",
            _ => "provider_accounts::portable::other",
        }
    }
}

/// Revocation evidence still missing for a portable account key, as
/// `(kind, target)` pairs.
pub(super) fn missing(receipt: &Receipt) -> Vec<(&'static str, String)> {
    if !receipt
        .revocation
        .as_ref()
        .is_some_and(|plan| plan.portable_credentials)
    {
        return Vec::new();
    }
    let Some(local) = &receipt.portable_wipe else {
        return vec![(
            "portable_vault_wipe",
            receipt.account_id.as_str().to_owned(),
        )];
    };
    local
        .machines
        .iter()
        .filter(|target| {
            !receipt
                .portable_remote_wipes
                .get(&target.machine_id)
                .is_some_and(|wipe| {
                    wipe.recipient_fingerprint == target.recipient_fingerprint
                        && wipe.generation >= local.generation
                })
        })
        .map(|target| ("portable_replica_wipe", target.machine_id.clone()))
        .collect()
}

type BoxedUnitFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>>;
type BoxedAsyncAction<'a> = Box<dyn FnOnce() -> BoxedUnitFuture<'a> + Send + 'a>;

impl Store {
    /// Run `action` while the owner's account lock holds: the account is
    /// available, serves the caller (`serves`), and for sessions the exact
    /// row is inserted or locked. Revocation, disabling and key commits take
    /// the same lock, so none can complete inside `action`. `action` must not
    /// reenter Store; it is bounded to a vault check plus one write/projection.
    pub async fn with_portable_account<
        T: Send,
        F: std::future::Future<Output = Result<T>> + Send,
    >(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        usage: Use<'_>,
        call: PortableCall,
        serves: impl Fn(&Account) -> bool + Sync,
        action: impl FnOnce() -> F + Send,
    ) -> Result<T> {
        let mut out: Option<T> = None;
        let slot = &mut out;
        let origin = call.origin(&usage);
        // Keep the backend transaction futures out of every caller's
        // async state (including session dispatch and worker admission).
        Box::pin(self.with_portable_account_inner(
            owner,
            account,
            usage,
            origin,
            &serves,
            Box::new(move || {
                let fut = action();
                Box::pin(async move {
                    *slot = Some(fut.await?);
                    Ok(())
                })
            }),
        ))
        .await?;
        Ok(out.expect("with_portable_account completed without producing output"))
    }

    #[allow(clippy::too_many_lines)] // One shared admission transaction; the projection mirror is part of it.
    async fn with_portable_account_inner<'a>(
        &'a self,
        owner: &'a str,
        account: &'a ProviderAccountId,
        usage: Use<'a>,
        origin: &'static str,
        serves: &'a (dyn Fn(&Account) -> bool + Sync),
        action: BoxedAsyncAction<'a>,
    ) -> Result<()> {
        ensure!(!account.is_default(), "named_account_required");
        if let Use::Insert(m)
        | Use::InsertWithEnrollment(m, _, _)
        | Use::Existing(m)
        | Use::Off(m) = &usage
        {
            ensure!(
                m.owner_user_id.as_deref() == Some(owner)
                    && &m.provider_account_id == account
                    && !m.provider_version.is_empty()
                    && !m.provider_generation_digest.is_empty()
                    && m.provider_auth_generation
                        .is_some_and(|generation| generation > 0),
                "portable_session_scope_mismatch"
            );
        }
        if let (StorageBackend::Sqlite(db), Use::Existing(meta)) = (&self.backend, &usage) {
            return sqlite_existing(&db.pool, meta, owner, origin, Some(serves), action).await;
        }
        if let (StorageBackend::Sqlite(db), Use::Off(meta)) = (&self.backend, &usage) {
            return sqlite_existing(&db.pool, meta, owner, origin, None, action).await;
        }
        match &usage {
            Use::Commit => self
                .mark_portable(owner, account, None, serves, (None, None), &mut || Ok(()))
                .await
                .map(drop)?,
            Use::SignIn(identity) => {
                self.mark_portable(
                    owner,
                    account,
                    Some(identity),
                    serves,
                    (None, None),
                    &mut || Ok(()),
                )
                .await
                .map(drop)?;
            }
            Use::Insert(_)
            | Use::InsertWithEnrollment(_, _, _)
            | Use::Existing(_)
            | Use::Off(_)
            | Use::Observe => {}
        }
        let holds = match &usage {
            Use::Observe => Some(self.decide_by_holds().await),
            _ => None,
        };
        macro_rules! admit { ($db:expr, $enroll_fn:path, $created_column:literal, $created_expr:literal, $backend:ident, $mirror:path) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            let locked = sqlite_observe::query_origin(origin, sql::query(LOCK_OWNER)
                .bind(owner).execute(&mut *tx)).await?;
            ensure!(locked.rows_affected() == 1, "account_unavailable");
            let value: String = sql::query_scalar("SELECT value FROM provider_account_registries WHERE owner_user_id=$1")
                .bind(owner).fetch_one(&mut *tx).await?;
            let registry: Registry = serde_json::from_str(&value)?;
            let index = registry.accounts.iter().position(|a| &a.id == account && a.available() && serves(a));
            let admitted = match usage {
                Use::Off(_) => is_off(&registry, account),
                _ => index.is_some(),
            };
            ensure!(admitted, "account_unavailable");
            let index = index.unwrap_or_default();
            match usage {
                Use::Commit | Use::SignIn(_) => {
                    // Marked (and bound) durably by `mark_portable` before this
                    // lock: a vault write never precedes its revocation mark.
                    let current = &registry.accounts[index];
                    ensure!(current.portable_credentials, "portable_credentials_unmarked");
                    if let Use::SignIn(identity) = usage {
                        let fingerprint = identity.fingerprint(&current.provider_id).map_err(|code| anyhow::anyhow!(code))?;
                        ensure!(current.identity_fingerprint.as_ref() == Some(&fingerprint), "native_identity_mismatch");
                    }
                }
                Use::Insert(m) | Use::InsertWithEnrollment(m, _, _) => {
                    let (enrollment, enrolled_out) = match usage {
                        Use::InsertWithEnrollment(_, e, out) => (Some(e), Some(out)),
                        _ => (None, None),
                    };
                    ensure!(m.status == crate::agent_model::Status::Starting, "portable_session_scope_mismatch");
                    insert_portable_session!(tx, m, $created_column, $created_expr, $mirror);
                    let enrolled = $enroll_fn(&mut tx, m, enrollment).await?;
                    if let Some(slot) = enrolled_out {
                        *slot = enrolled;
                    }
                }
                Use::Observe => {
                    observe_account_admitted!(holds, tx, account, &registry.accounts[index].provider_id);
                }
                Use::Existing(m) | Use::Off(m) => {
                    let row = sql::query("UPDATE sessions SET id=id WHERE id=$1 AND COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END)=$2 AND provider_account_id=$3 AND machine_id=$4 AND provider=$5 AND provider_version=$6 AND provider_generation_digest=$7 AND provider_auth_generation=$8")
                        .bind(&m.id).bind(owner).bind(account.as_str()).bind(&m.machine_id).bind(&m.provider)
                        .bind(&m.provider_version).bind(&m.provider_generation_digest)
                        .bind(m.provider_auth_generation.map(i64::try_from).transpose()?).execute(&mut *tx).await?;
                    ensure!(row.rows_affected() == 1, "portable_session_binding_changed");
                }
            }
            let result = run_observed_action!($backend, tx, action)?;
            sql::commit(tx).await?;
            result
        }}; }
        match &self.backend {
            StorageBackend::Postgres(db) => admit!(
                db,
                crate::store::experiments::enroll_session_in_tx_pg,
                "created_at",
                "COALESCE(to_timestamp($19::bigint::double precision / 1000), now())",
                pg,
                crate::store::session_agents::mirror_pg
            ),
            StorageBackend::Sqlite(db) => admit!(
                db,
                crate::store::experiments::enroll_session_in_tx_sqlite,
                "created_at_ms",
                "COALESCE($19, CAST(strftime('%s', 'now') AS INTEGER) * 1000)",
                sqlite,
                crate::store::session_agents::mirror_sqlite
            ),
        }
        Ok(())
    }

    /// The owner of a named account. Machine refresh evidence names only the
    /// account; it is admitted under this owner's lock, never another's.
    pub async fn provider_account_owner(
        &self,
        account: &ProviderAccountId,
    ) -> Result<Option<String>> {
        let query =
            "SELECT owner_user_id,value FROM provider_account_registries ORDER BY owner_user_id";
        let rows: Vec<(String, String)> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(query).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(query).fetch_all(&db.pool).await?,
        };
        for (owner, value) in rows {
            let registry: Registry = serde_json::from_str(&value)?;
            if registry
                .accounts
                .iter()
                .any(|candidate| &candidate.id == account)
            {
                return Ok(Some(owner));
            }
        }
        Ok(None)
    }

    /// The highest native login generation the account ever reserved on any
    /// Machine (0 if none). Vault generations are issued above it, so a
    /// vault-bound session never names a native profile.
    pub async fn native_generation_floor(
        &self,
        owner: &str,
        account: &ProviderAccountId,
    ) -> Result<u64> {
        let query = "SELECT MAX(generation) FROM provider_native_generations WHERE owner_user_id=$1 AND account_id=$2";
        let value: Option<i64> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar(query)
                    .bind(owner)
                    .bind(account.as_str())
                    .fetch_one(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar(query)
                    .bind(owner)
                    .bind(account.as_str())
                    .fetch_one(&db.pool)
                    .await?
            }
        };
        Ok(u64::try_from(value.unwrap_or(0))?)
    }

    /// Record the wiped account vault generation and fix the Machines that
    /// must acknowledge it. Identical replay returns the original record.
    pub async fn record_portable_local_wipe(
        &self,
        owner: &str,
        operation: &str,
        generation: u64,
    ) -> Result<LocalWipe> {
        ensure!(generation < u64::MAX, "invalid_wipe_generation");
        macro_rules! record { ($db:expr, $revoked:literal) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            let mut receipt = locked_revocation!(tx, owner, operation);
            if let Some(old) = &receipt.portable_wipe {
                ensure!(old.generation == generation, "portable_wipe_conflict");
                return Ok(old.clone());
            }
            let machines: Vec<(String, String)> = sql::query_as(concat!("SELECT id,encryption_public_key FROM machines WHERE ", $revoked, " IS NULL AND encryption_public_key IS NOT NULL ORDER BY id"))
                .fetch_all(&mut *tx).await?;
            let wipe = LocalWipe { generation, machines: if generation == 0 { Vec::new() } else {
                machines.into_iter().map(|(machine_id, key)| Target { machine_id, recipient_fingerprint: crate::digest::hex_sha256(key.as_bytes()) }).collect()
            } };
            receipt.portable_wipe = Some(wipe.clone());
            sql::query("UPDATE provider_account_operations SET result=$3 WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).bind(serde_json::to_string(&receipt)?).execute(&mut *tx).await?;
            sql::commit(tx).await?;
            wipe
        }}; }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => record!(db, "revoked_at"),
            StorageBackend::Sqlite(db) => record!(db, "revoked_at_ms"),
        })
    }

    /// Record one Machine's authenticated wipe acknowledgement. The Machine
    /// must be a fixed target, still enrolled with the same key and connected.
    pub async fn record_portable_remote_wipe(
        &self,
        owner: &str,
        operation: &str,
        evidence: &RemoteWipe,
        connection_is_current: impl FnOnce() -> bool + Send,
    ) -> Result<RemoteWipe> {
        let mut check = Some(connection_is_current);
        let mut run = || check.take().expect("connection_is_current invoked once")();
        self.record_portable_remote_wipe_inner(owner, operation, evidence, &mut run)
            .await
    }

    async fn record_portable_remote_wipe_inner(
        &self,
        owner: &str,
        operation: &str,
        evidence: &RemoteWipe,
        connection_is_current: &mut (dyn FnMut() -> bool + Send),
    ) -> Result<RemoteWipe> {
        macro_rules! record { ($db:expr, $revoked:literal) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            let mut receipt = locked_revocation!(tx, owner, operation);
            if let Some(old) = receipt.portable_remote_wipes.get(&evidence.machine_id) {
                ensure!(old == evidence, "portable_wipe_conflict");
                return Ok(old.clone());
            }
            let local = receipt.portable_wipe.as_ref().ok_or_else(|| anyhow::anyhow!("portable_vault_wipe_missing"))?;
            ensure!(local.machines.iter().any(|target| target.machine_id == evidence.machine_id
                && target.recipient_fingerprint == evidence.recipient_fingerprint)
                && evidence.generation >= local.generation && evidence.generation < u64::MAX, "portable_wipe_scope_mismatch");
            let key: Option<String> = sql::query_scalar(concat!("SELECT encryption_public_key FROM machines WHERE id=$1 AND ", $revoked, " IS NULL"))
                .bind(&evidence.machine_id).fetch_optional(&mut *tx).await?.flatten();
            ensure!(key.is_some_and(|key| crate::digest::hex_sha256(key.as_bytes()) == evidence.recipient_fingerprint), "machine_enrollment_changed");
            ensure!(connection_is_current(), "machine_connection_changed");
            receipt.portable_remote_wipes.insert(evidence.machine_id.clone(), evidence.clone());
            sql::query("UPDATE provider_account_operations SET result=$3 WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).bind(serde_json::to_string(&receipt)?).execute(&mut *tx).await?;
            sql::commit(tx).await?;
            evidence.clone()
        }}; }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => record!(db, "revoked_at"),
            StorageBackend::Sqlite(db) => record!(db, "revoked_at_ms"),
        })
    }
}

mod sign_in;
pub use sign_in::SignInLogin;
#[cfg(test)]
mod off_tests;
#[cfg(test)]
mod sign_in_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::provider_accounts::{Change, Mutation, MutationResult};

    const OWNER: &str = "fedcba9876543210fedcba9876543210";

    async fn fixture(root: &std::path::Path) -> (Store, String) {
        let url = format!("sqlite://{}", root.join("db.sqlite3").display());
        let store = Store::connect(&url, root.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        let key = {
            use base64::Engine as _;
            let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([6; 32]));
            base64::engine::general_purpose::STANDARD.encode(public.as_bytes())
        };
        let token = store
            .create_machine_enrollment("hawk", "hawk", 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&token, &format!("ssh-ed25519 {key}"), &key)
            .await
            .unwrap();
        (store, crate::digest::hex_sha256(key.as_bytes()))
    }

    async fn mutate(store: &Store, operation: &str, revision: i64, change: Change) -> Receipt {
        let input = Mutation {
            expected_revision: revision,
            change,
        };
        match store
            .mutate_provider_accounts(OWNER, operation, &input)
            .await
            .unwrap()
        {
            MutationResult::Applied(receipt) => receipt,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn event_projection_must_recheck_if_revocation_commits_during_read() {
        let root = tempfile::tempdir().unwrap();
        let (store, _) = fixture(root.path()).await;
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!()
        };
        let id = mutate(
            &store,
            "create",
            0,
            Change::Create {
                provider_id: "claude-deepseek".into(),
                label: "fixture".into(),
            },
        )
        .await
        .account_id;
        let mut tx = sql::begin(&db.pool).await.unwrap();
        let value: String = sql::query_scalar(
            "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
        )
        .bind(OWNER)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let registry: Registry = serde_json::from_str(&value).unwrap();
        assert!(
            registry
                .accounts
                .iter()
                .any(|a| a.id == id && a.available())
        );
        mutate(&store, "revoke", 1, Change::BeginRevocation { id }).await;
        assert!(!promote_snapshot(&mut tx, "test").await.unwrap());
        sql::rollback(tx).await.unwrap();
        let mut tx = sql::begin(&db.pool).await.unwrap();
        assert!(promote_snapshot(&mut tx, "test").await.unwrap());
        let changed: i64 = sql::query_scalar("SELECT changes()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(changed, 0);
    }

    #[test]
    fn portable_observation_call_sites_have_distinct_bounded_origins() {
        let meta = crate::store::fixtures::session("sess-observed-portable");
        let existing = Use::Existing(&meta);
        let labels = [
            PortableCall::Vault.origin(&Use::Commit),
            PortableCall::Refresh.origin(&Use::Commit),
            PortableCall::Registration.origin(&Use::Insert(&meta)),
            PortableCall::Registration.origin(&existing),
            PortableCall::Release.origin(&existing),
            PortableCall::EventObservation.origin(&existing),
            PortableCall::EventProjection.origin(&existing),
            PortableCall::WorkerSnapshot.origin(&existing),
            PortableCall::Command.origin(&existing),
            PortableCall::Usage.origin(&Use::Observe),
            PortableCall::Other.origin(&existing),
        ];
        assert!(
            labels.iter().all(
                |label| label.starts_with("provider_accounts::portable::") && label.len() <= 80
            )
        );
        assert_eq!(
            labels
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            labels.len()
        );
    }

    #[tokio::test]
    async fn revocation_wipes_a_portable_key_everywhere_before_completing() {
        let root = tempfile::tempdir().unwrap();
        let (store, fingerprint) = fixture(root.path()).await;
        let create = Change::Create {
            provider_id: "claude-deepseek".into(),
            label: "DeepSeek".into(),
        };
        let id = mutate(&store, "create", 0, create).await.account_id;
        let commit = |store: &Store| {
            let (store, id) = (store.clone(), id.clone());
            async move {
                store
                    .with_portable_account(
                        OWNER,
                        &id,
                        Use::Commit,
                        PortableCall::Other,
                        |_| true,
                        || async { Ok(()) },
                    )
                    .await
            }
        };
        commit(&store).await.unwrap();
        let registry = store.provider_accounts(OWNER).await.unwrap();
        assert!(registry.accounts[0].portable_credentials);
        // The marker is not an owner-visible edit.
        assert_eq!(registry.revision, 1);
        let revoke = mutate(
            &store,
            "revoke",
            1,
            Change::BeginRevocation { id: id.clone() },
        )
        .await;
        assert!(revoke.revocation.as_ref().unwrap().portable_credentials);
        // A revoking account never receives another key.
        assert!(commit(&store).await.is_err());
        assert!(
            !store
                .complete_provider_revocation(OWNER, "revoke")
                .await
                .unwrap()
        );
        let wiped = store
            .record_portable_local_wipe(OWNER, "revoke", 2)
            .await
            .unwrap();
        assert_eq!(
            wiped.machines,
            vec![Target {
                machine_id: "hawk".into(),
                recipient_fingerprint: fingerprint.clone()
            }]
        );
        assert!(
            store
                .record_portable_local_wipe(OWNER, "revoke", 3)
                .await
                .is_err()
        );
        assert!(
            !store
                .complete_provider_revocation(OWNER, "revoke")
                .await
                .unwrap()
        );
        let evidence = |generation| RemoteWipe {
            machine_id: "hawk".into(),
            recipient_fingerprint: fingerprint.clone(),
            generation,
        };
        for (wipe, connected) in [(evidence(1), true), (evidence(2), false)] {
            assert!(
                store
                    .record_portable_remote_wipe(OWNER, "revoke", &wipe, || connected)
                    .await
                    .is_err()
            );
        }
        let mut stranger = evidence(2);
        stranger.recipient_fingerprint = "other".into();
        assert!(
            store
                .record_portable_remote_wipe(OWNER, "revoke", &stranger, || true)
                .await
                .is_err()
        );
        store
            .record_portable_remote_wipe(OWNER, "revoke", &evidence(2), || true)
            .await
            .unwrap();
        assert!(
            store
                .complete_provider_revocation(OWNER, "revoke")
                .await
                .unwrap()
        );
        let readiness = store
            .provider_revocation_readiness(OWNER, "revoke")
            .await
            .unwrap();
        assert!(readiness.missing.is_empty());
    }
}
