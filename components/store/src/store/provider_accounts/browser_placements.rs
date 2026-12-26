//! Durable Machine browser placements: where an account's browser profile
//! lives. Committed under the owner lock before an open is dispatched, read
//! for state queries and captured into the account's revocation plan under
//! the same lock. Removed only by confirmed revocation evidence. Never
//! dispatch authority or evidence that an instance is running.
use super::super::{StorageBackend, Store};
use crate::provider_account::ProviderAccountId;
use crate::store::observed_sql as sql;
use crate::store::provider_accounts::registry_rows::{RegistryRow, RegistryRows as _};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub account_id: ProviderAccountId,
    pub machine_id: String,
    pub instance_id: String,
    pub profile_revision: u64,
    pub last_open_ms: i64,
}

/// A pending revoke is scoped to one placement, independent of its mutable
/// last-open timestamp and later inventory observations.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Retirement {
    pub operation_id: String,
    pub before_revision: u64,
}

// The separator is outside valid_id, so caller operation IDs cannot collide.
pub(super) fn retirement_slot(account: &ProviderAccountId, machine: &str) -> String {
    format!("browser-retire:{}:{machine}", account.as_str())
}

#[derive(Serialize, Deserialize)]
struct PendingRetirement {
    // All owner-wide scans of the operation ledger read a Receipt.
    #[serde(flatten)]
    receipt: super::Receipt,
    retirement: Retirement,
}

/// Why the owner lock refused to admit a placement; the open fails with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The account does not exist, is disabled or is being revoked.
    AccountUnavailable,
    /// The owner has not enabled the browser for the account.
    BrowserNotEnabled,
    /// The member left the share, or the share is gone or being deleted.
    ShareChanged,
    /// The share's browser already lives on another Machine.
    ShareElsewhere,
    /// A revoke may have completed on the Machine without a Controller receipt.
    RetirementPending,
}

impl Refusal {
    pub const fn code(self) -> &'static str {
        match self {
            Self::AccountUnavailable => "account_unavailable",
            Self::BrowserNotEnabled => "browser_not_enabled",
            Self::ShareChanged => "browser_share_changed",
            Self::ShareElsewhere => "browser_not_placed",
            Self::RetirementPending => "browser_retirement_pending",
        }
    }
}

// Both open paths take the placement row lock through the upsert. Check
// the retirement slot in a separate statement *after* acquiring that lock:
// a concurrent begin_browser_retirement may have committed while we waited.
// Roll back the tentative open so it cannot outlive a cached revoke reply.
macro_rules! admit_placement {
    ($tx:ident, $owner:expr, $account:expr, $machine:expr, $instance:expr, $now:expr) => {{
        let account = $account;
        sql::query("INSERT INTO browser_placements (owner_user_id,account_id,machine_id,instance_id,profile_revision,last_open_ms) VALUES ($1,$2,$3,$4,0,$5) ON CONFLICT (owner_user_id,account_id,machine_id) DO UPDATE SET instance_id=excluded.instance_id,last_open_ms=excluded.last_open_ms")
            .bind($owner).bind(account.as_str()).bind($machine).bind($instance).bind($now)
            .execute(&mut *$tx).await?;
        let slot = $crate::store::provider_accounts::browser_placements::retirement_slot(account, $machine);
        let pending: i64 = sql::query_scalar("SELECT COUNT(*) FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
            .bind($owner).bind(slot).fetch_one(&mut *$tx).await?;
        if pending != 0 {
            sql::rollback($tx).await?;
            return Ok(Err(Refusal::RetirementPending));
        }
    }};
}
pub(super) use admit_placement;

impl Store {
    /// Persist the Machine operation before dispatch. A lost reply may have
    /// already advanced the placement through asynchronous inventory.
    pub async fn begin_browser_retirement(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
        expected: u64,
    ) -> Result<Option<Retirement>> {
        let slot = retirement_slot(account, machine);
        macro_rules! begin { ($db:expr) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            let revision: Option<i64> = sql::query_scalar("UPDATE browser_placements SET profile_revision=profile_revision WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3 RETURNING profile_revision")
                .bind(owner).bind(account.as_str()).bind(machine).fetch_optional(&mut *tx).await?;
            let Some(revision) = revision else { return Ok(None) };
            let current = u64::try_from(revision)?;
            let existing: Option<String> = sql::query_scalar("SELECT result FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(&slot).fetch_optional(&mut *tx).await?;
            let pending = if let Some(value) = existing {
                serde_json::from_str::<PendingRetirement>(&value)?
            } else {
                if current != expected { return Ok(None); }
                let pending = PendingRetirement {
                    receipt: super::Receipt { account_id: account.clone(), ..Default::default() },
                    retirement: Retirement {
                        operation_id: format!("revoke-{}", uuid::Uuid::new_v4().simple()),
                        before_revision: current,
                    },
                };
                sql::query("INSERT INTO provider_account_operations (owner_user_id,operation_id,request_hash,result) VALUES ($1,$2,$3,$4)")
                    .bind(owner).bind(&slot).bind(&pending.retirement.operation_id)
                    .bind(serde_json::to_string(&pending)?).execute(&mut *tx).await?;
                pending
            };
            if expected != current && expected != pending.retirement.before_revision { return Ok(None); }
            sql::commit(tx).await?;
            Some(pending.retirement)
        }} }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => begin!(db),
            StorageBackend::Sqlite(db) => begin!(db),
        })
    }

    /// Commit the placement an open is about to create, before the open is
    /// dispatched, under the owner lock that revocation capture takes. A
    /// revocation that begins afterwards captures it; one that began before
    /// is seen here as an unavailable account and refuses the open. An
    /// existing placement keeps its profile revision; a new one starts at 0
    /// until the Machine reports its revision. The placement is retained
    /// whatever the open's outcome: an unanswered open may still have run.
    pub async fn admit_browser_placement(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine_id: &str,
        instance_id: &str,
        now_ms: i64,
    ) -> Result<std::result::Result<(), Refusal>> {
        macro_rules! admit {
            ($db:expr) => {{
                let mut tx = sql::begin(&$db.pool).await?;
                let locked = sqlite_observe::query_origin(
                    "provider_accounts::browser_placements",
                    tx.lock_registry(owner),
                )
                .await?;
                if !locked {
                    return Ok(Err(Refusal::AccountUnavailable));
                }
                let registry = RegistryRow::found(tx.registry_row(owner).await?)?.registry()?;
                let entry = registry.accounts.iter().find(|entry| &entry.id == account);
                match entry {
                    Some(entry) if !entry.available() => {
                        return Ok(Err(Refusal::AccountUnavailable));
                    }
                    Some(entry) if !entry.browser_enabled => {
                        return Ok(Err(Refusal::BrowserNotEnabled));
                    }
                    Some(_) => {}
                    None => return Ok(Err(Refusal::AccountUnavailable)),
                }
                admit_placement!(tx, owner, account, machine_id, instance_id, now_ms);
                sql::commit(tx).await?;
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => admit!(db),
            StorageBackend::Sqlite(db) => admit!(db),
        }
        Ok(Ok(()))
    }

    /// Record the profile revision the Machine reported for an existing
    /// placement. Never creates one: a placement removed by revocation
    /// evidence stays removed.
    pub async fn record_browser_profile_revision(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine_id: &str,
        profile_revision: u64,
    ) -> Result<()> {
        macro_rules! write { ($db:expr) => {{
            sql::query("UPDATE browser_placements SET profile_revision=$4 WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3")
                .bind(owner).bind(account.as_str()).bind(machine_id)
                .bind(i64::try_from(profile_revision).unwrap_or(i64::MAX))
                .execute(&$db.pool).await?;
        }} }
        match &self.backend {
            StorageBackend::Postgres(db) => write!(db),
            StorageBackend::Sqlite(db) => write!(db),
        }
        Ok(())
    }

    pub async fn upsert_browser_placement(&self, owner: &str, placement: &Placement) -> Result<()> {
        macro_rules! write { ($db:expr) => {{
            sql::query("INSERT INTO browser_placements (owner_user_id,account_id,machine_id,instance_id,profile_revision,last_open_ms) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (owner_user_id,account_id,machine_id) DO UPDATE SET instance_id=excluded.instance_id,profile_revision=excluded.profile_revision,last_open_ms=excluded.last_open_ms")
                .bind(owner).bind(placement.account_id.as_str()).bind(&placement.machine_id).bind(&placement.instance_id)
                .bind(i64::try_from(placement.profile_revision).unwrap_or(i64::MAX)).bind(placement.last_open_ms)
                .execute(&$db.pool).await?;
        }} }
        match &self.backend {
            StorageBackend::Postgres(db) => write!(db),
            StorageBackend::Sqlite(db) => write!(db),
        }
        Ok(())
    }

    pub async fn browser_placements(
        &self,
        owner: &str,
        account: &ProviderAccountId,
    ) -> Result<Vec<Placement>> {
        macro_rules! read { ($db:expr) => {
            sql::query_as::<_, (String, String, i64, i64)>("SELECT machine_id,instance_id,profile_revision,last_open_ms FROM browser_placements WHERE owner_user_id=$1 AND account_id=$2 ORDER BY machine_id")
                .bind(owner).bind(account.as_str()).fetch_all(&$db.pool).await?
        }; }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(rows
            .into_iter()
            .map(
                |(machine_id, instance_id, profile_revision, last_open_ms)| Placement {
                    account_id: account.clone(),
                    machine_id,
                    instance_id,
                    profile_revision: u64::try_from(profile_revision).unwrap_or(0),
                    last_open_ms,
                },
            )
            .collect())
    }

    /// Include offline Machines when auditing placements at Controller startup.
    pub async fn browser_placement_machines(&self) -> Result<Vec<String>> {
        let query = "SELECT DISTINCT machine_id FROM browser_placements";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => sql::query_scalar(query).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_scalar(query).fetch_all(&db.pool).await?,
        })
    }

    /// Every placement on one Machine, across owners: what a reconnected
    /// Machine is asked about.
    pub async fn browser_placements_on_machine(
        &self,
        machine_id: &str,
    ) -> Result<Vec<(String, ProviderAccountId)>> {
        macro_rules! read { ($db:expr) => {
            sql::query_as::<_, (String, String)>("SELECT owner_user_id,account_id FROM browser_placements WHERE machine_id=$1 ORDER BY owner_user_id,account_id")
                .bind(machine_id).fetch_all(&$db.pool).await?
        }; }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(rows
            .into_iter()
            .filter_map(|(owner, account)| {
                ProviderAccountId::try_from(account)
                    .ok()
                    .map(|account| (owner, account))
            })
            .collect())
    }

    /// Machines holding a native credential generation of the account: where
    /// its CLI runs, so where its browser belongs.
    pub async fn native_generation_machines(
        &self,
        owner: &str,
        account: &ProviderAccountId,
    ) -> Result<Vec<String>> {
        macro_rules! read { ($db:expr) => {
            sql::query_scalar::<_, String>("SELECT machine_id FROM provider_native_generations WHERE owner_user_id=$1 AND account_id=$2 ORDER BY machine_id")
                .bind(owner).bind(account.as_str()).fetch_all(&$db.pool).await?
        }; }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        })
    }

    pub async fn remove_browser_placement(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine_id: &str,
    ) -> Result<()> {
        macro_rules! delete { ($db:expr) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            sql::query("DELETE FROM browser_placements WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3")
                .bind(owner).bind(account.as_str()).bind(machine_id).execute(&mut *tx).await?;
            sql::query("DELETE FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(retirement_slot(account, machine_id)).execute(&mut *tx).await?;
            sql::query("DELETE FROM browser_pending_navigations WHERE owner_user_id=$1 AND browser_key=$2 AND machine_id=$3")
                .bind(owner).bind(account.as_str()).bind(machine_id).execute(&mut *tx).await?;
            sql::commit(tx).await?;
        }} }
        match &self.backend {
            StorageBackend::Postgres(db) => delete!(db),
            StorageBackend::Sqlite(db) => delete!(db),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn placements_are_owner_and_account_scoped_and_replace_per_machine() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(
            &format!(
                "sqlite://{}?mode=rwc",
                dir.path().join("browser.db").display()
            ),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        store.migrate().await.unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let placement = Placement {
            account_id: account.clone(),
            machine_id: "ovh".into(),
            instance_id: "b-1".into(),
            profile_revision: 1,
            last_open_ms: 10,
        };
        store
            .upsert_browser_placement("owner", &placement)
            .await
            .unwrap();
        store
            .upsert_browser_placement(
                "owner",
                &Placement {
                    profile_revision: 2,
                    last_open_ms: 20,
                    ..placement.clone()
                },
            )
            .await
            .unwrap();
        let listed = store.browser_placements("owner", &account).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].profile_revision, 2);
        assert_eq!(listed[0].last_open_ms, 20);
        assert!(
            store
                .browser_placements("other", &account)
                .await
                .unwrap()
                .is_empty()
        );
        store
            .remove_browser_placement("owner", &account, "ovh")
            .await
            .unwrap();
        assert!(
            store
                .browser_placements("owner", &account)
                .await
                .unwrap()
                .is_empty()
        );
    }

    async fn sqlite_store(dir: &tempfile::TempDir) -> Store {
        let store = Store::connect(
            &format!(
                "sqlite://{}?mode=rwc",
                dir.path().join("browser.db").display()
            ),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        store.migrate().await.unwrap();
        store
    }

    async fn apply(
        store: &Store,
        owner: &str,
        operation: &str,
        change: super::super::Change,
    ) -> super::super::Receipt {
        let revision = store
            .provider_accounts(owner)
            .await
            .map_or(0, |registry| registry.revision);
        match store
            .mutate_provider_accounts(
                owner,
                operation,
                &super::super::Mutation {
                    expected_revision: revision,
                    change,
                },
            )
            .await
            .unwrap()
        {
            super::super::MutationResult::Applied(receipt) => receipt,
            other => panic!("{operation}: {other:?}"),
        }
    }

    async fn created_account(store: &Store, owner: &str) -> ProviderAccountId {
        apply(
            store,
            owner,
            "create",
            super::super::Change::Create {
                provider_id: "claude-code".into(),
                label: "Test".into(),
            },
        )
        .await
        .account_id
    }

    async fn enable_browser(store: &Store, owner: &str, account: &ProviderAccountId) {
        apply(
            store,
            owner,
            "enable-browser",
            super::super::Change::SetBrowserEnabled {
                id: account.clone(),
                enabled: true,
            },
        )
        .await;
    }

    #[tokio::test]
    async fn placements_are_admitted_only_for_an_enabled_browser_and_keep_their_revision() {
        let dir = tempfile::tempdir().unwrap();
        let store = sqlite_store(&dir).await;
        let owner = "owner";
        let missing: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert_eq!(
            store
                .admit_browser_placement(owner, &missing, "ovh", "b-1", 1)
                .await
                .unwrap(),
            Err(Refusal::AccountUnavailable)
        );
        let account = created_account(&store, owner).await;
        // The account exists, but its browser is off: nothing is placed.
        assert_eq!(
            store
                .admit_browser_placement(owner, &account, "ovh", "b-1", 1)
                .await
                .unwrap(),
            Err(Refusal::BrowserNotEnabled)
        );
        assert!(
            store
                .browser_placements(owner, &account)
                .await
                .unwrap()
                .is_empty()
        );
        enable_browser(&store, owner, &account).await;
        store
            .admit_browser_placement(owner, &account, "ovh", "b-1", 10)
            .await
            .unwrap()
            .unwrap();
        let placed = store.browser_placements(owner, &account).await.unwrap();
        assert_eq!(
            (placed[0].profile_revision, placed[0].last_open_ms),
            (0, 10)
        );
        store
            .record_browser_profile_revision(owner, &account, "ovh", 4)
            .await
            .unwrap();
        // A later admission keeps the reported revision.
        store
            .admit_browser_placement(owner, &account, "ovh", "b-1", 20)
            .await
            .unwrap()
            .unwrap();
        let placed = store.browser_placements(owner, &account).await.unwrap();
        assert_eq!(
            (placed[0].profile_revision, placed[0].last_open_ms),
            (4, 20)
        );
        assert_eq!(
            store.browser_placements_on_machine("ovh").await.unwrap(),
            vec![(owner.to_owned(), account.clone())]
        );
    }

    #[tokio::test]
    async fn revocation_captures_admitted_placements_and_refuses_later_opens() {
        let dir = tempfile::tempdir().unwrap();
        let store = sqlite_store(&dir).await;
        let owner = "owner";
        let account = created_account(&store, owner).await;
        enable_browser(&store, owner, &account).await;
        // Committed before dispatch: an open that never answered still
        // leaves its placement for the revocation plan.
        store
            .admit_browser_placement(owner, &account, "ovh", "b-1", 10)
            .await
            .unwrap()
            .unwrap();
        let receipt = apply(
            &store,
            owner,
            "revoke",
            super::super::Change::BeginRevocation {
                id: account.clone(),
            },
        )
        .await;
        assert_eq!(receipt.revocation.unwrap().browsers.len(), 1);
        assert_eq!(
            store
                .admit_browser_placement(owner, &account, "hawk", "b-2", 30)
                .await
                .unwrap(),
            Err(Refusal::AccountUnavailable)
        );
        assert_eq!(
            store
                .browser_placements(owner, &account)
                .await
                .unwrap()
                .len(),
            1
        );
        // A revision report never recreates a removed placement.
        store
            .remove_browser_placement(owner, &account, "ovh")
            .await
            .unwrap();
        store
            .record_browser_profile_revision(owner, &account, "ovh", 5)
            .await
            .unwrap();
        assert!(
            store
                .browser_placements(owner, &account)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_retired_card_key_is_never_admitted_as_a_browser() {
        let dir = tempfile::tempdir().unwrap();
        let store = sqlite_store(&dir).await;
        let owner = "owner";
        let named = created_account(&store, owner).await;
        enable_browser(&store, owner, &named).await;
        let lynx = super::super::legacy_cards::browser_key(owner, "anthropic");
        assert_ne!(lynx, named);
        assert_eq!(
            store
                .admit_browser_placement(owner, &lynx, "ovh", "b-l", 1)
                .await
                .unwrap(),
            Err(Refusal::AccountUnavailable)
        );
        store
            .admit_browser_placement(owner, &named, "ovh", "b-n", 1)
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .browser_placements(owner, &lynx)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
