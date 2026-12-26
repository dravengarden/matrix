//! Durable account controls of named-only Providers (`crate::account_controls`):
//! the per-account state and the Machine fences the Controller owes each
//! account's daemon. Every state change that
//! requires fences writes them in the same transaction, so a fence is never
//! lost between the durable state and the Machine command.
//!
//! All SQL on holds and fences is here and in `ledger`. Transactions of other
//! domains read a hold through [`ReadHold`].

use self::ledger::HoldTables;
use super::ledger_place::{MARKS, Stay};
use super::provider_accounts::Registry;
use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::account_controls::transition::{self, Stored, bounded};
use crate::account_controls::{
    AccountState, Control, Fence, FenceState, claude_hold, fence_operation_id,
};
use crate::actor_ledger::CoreTables as _;
use crate::file_origin::{DataFile, Origins};
use crate::provider_account::AccountFenceAction;
use crate::store::{finish, observed_sql as sql};
use anyhow::{Context as _, Result};
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::RwLockReadGuard;

pub(super) mod changes;
pub(super) mod ledger;
#[cfg(test)]
mod ledger_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_home;
pub use changes::{AdmissionSeen, Changing};

/// Ask the ledger if it has the holds, and otherwise the main Store. The place is held
/// meanwhile, so a move waits, and a hold that is taken during one waits for its end.
/// What cannot say where the holds are fails, and nothing is opened by an error.
macro_rules! holds {
    ($store:expr, $ask:ident($($value:expr),*), $main:expr $(,)?) => {{
        let stay = $store.stay::<HoldTables>().await?;
        match stay.home() {
            Some(home) => ledger::$ask(home, $($value),*).await,
            None => $main,
        }
    }};
    // The same for a change. In the main Store its lock does what the other one does.
    ($store:expr, $changing:ident, change $ask:ident($($value:expr),*), $main:expr $(,)?) => {{
        let $changing = $store.changing_admission();
        let stay = $store.stay::<HoldTables>().await?;
        match stay.home() {
            Some(home) => {
                let alone = $store.change_holds_alone($changing).await;
                ledger::$ask(home, alone, $($value),*).await
            }
            None => $main,
        }
    }};
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

/// One state change of an account, with the fences it requires.
#[derive(Clone, Debug)]
pub struct StateChange<'a> {
    pub account_id: &'a str,
    pub owner_user_id: &'a str,
    pub provider_id: &'a str,
    pub state: AccountState,
    pub reason: &'a str,
    pub until_ms: Option<i64>,
    /// `Some(revision)` applies only over exactly that revision (`0`: no
    /// record yet); `None` applies over any (automatic transitions).
    pub expected_revision: Option<i64>,
    /// Replace the account's fence on each of these Machines.
    pub fence: Option<(AccountFenceAction, &'a [String])>,
    pub now_ms: i64,
}

/// An automatic transition of an account (a backend signal), applied in one
/// transaction: the state change (never lowering a more severe state, never
/// replacing `blocked`) and its stop fences.
#[derive(Clone, Debug)]
pub struct Raise<'a> {
    pub account_id: &'a str,
    pub owner_user_id: &'a str,
    pub provider_id: &'a str,
    /// The state to raise the account to, with its reason and end.
    pub state: (AccountState, &'a str, Option<i64>),
    /// Stop every unit of the account even when the state is not raised.
    pub stop_units: bool,
    /// The account's Machines, for the stop fences.
    pub machines: &'a [String],
    pub now_ms: i64,
}

type ControlRow = (
    String,
    String,
    String,
    String,
    String,
    Option<i64>,
    i64,
    i64,
);
type FenceRow = (String, String, String, String, String, String, i64);

fn control(row: ControlRow) -> Result<Control> {
    Ok(Control {
        account_id: row.0,
        owner_user_id: row.1,
        provider_id: row.2,
        state: AccountState::parse(&row.3).context("unknown stored account state")?,
        reason: row.4,
        until_ms: row.5,
        updated_at_ms: row.6,
        revision: row.7,
    })
}

fn fence(row: FenceRow) -> Result<Fence> {
    Ok(Fence {
        account_id: row.0,
        machine_id: row.1,
        action: match row.2.as_str() {
            "stop" => AccountFenceAction::Stop,
            "admit" => AccountFenceAction::Admit,
            _ => anyhow::bail!("unknown stored fence action"),
        },
        operation_id: row.3,
        state: match row.4.as_str() {
            "pending" => FenceState::Pending,
            "confirmed" => FenceState::Confirmed,
            _ => anyhow::bail!("unknown stored fence state"),
        },
        detail: row.5,
        updated_at_ms: row.6,
    })
}

/// The hold of an account as a transaction of another domain finds it. A state
/// that this release does not know never opens anything.
pub(super) struct StoredHold(Option<String>);

impl StoredHold {
    /// The stored state, if it refuses new units of the account.
    pub(super) fn refuses_units(self) -> Option<String> {
        self.0
            .filter(|state| AccountState::parse(state).is_none_or(AccountState::stops_units))
    }

    /// Whether the owner blocked the account.
    pub(super) fn blocked(&self) -> Result<bool> {
        let Some(state) = &self.0 else {
            return Ok(false);
        };
        let state = AccountState::parse(state).ok_or_else(|| anyhow::anyhow!("unavailable"))?;
        Ok(state == AccountState::Blocked)
    }
}

/// Stands for the state of every account on a transaction of the main Store once the
/// holds have left it, and while they leave. No release knows it as a state, so it
/// refuses.
const ELSEWHERE: &str = "in_the_home_ledger";

/// What a transaction of the main Store asks if it commits something that depends on
/// a hold. No hold in the ledger changes until this is dropped, and the holds do not
/// move, so whoever refuses the account meanwhile comes after the commit, as if both
/// were one transaction.
///
/// Take it before the transaction begins, take it once, and keep it until the commit:
/// a change waits for it, and may be waited for by the next one who decides.
pub(super) struct Deciding<'a> {
    // Dropped first: a move waits for `stay` and then changes the holds.
    _unchanged: Option<RwLockReadGuard<'a, ()>>,
    stay: Stay<'a>,
}

impl Deciding<'_> {
    /// The hold as the ledger has it, or the main Store on the caller's transaction.
    pub(super) async fn hold<C: ReadHold>(
        &self,
        main: &mut C,
        account_id: &str,
    ) -> Result<StoredHold> {
        match self.stay.home() {
            Some(home) => ledger::hold(home, account_id).await,
            None => main.hold(account_id).await,
        }
    }
}

/// Read a hold on the caller's own transaction. A second connection could
/// deadlock on `SQLite`. Every account is held once the holds are not here any more.
pub(super) trait ReadHold {
    fn hold(&mut self, account_id: &str) -> impl Future<Output = Result<StoredHold>> + Send;

    /// The same, and nobody changes the hold before the transaction ends.
    fn hold_shared(&mut self, account_id: &str) -> impl Future<Output = Result<StoredHold>> + Send;
}

const fn action_name(action: AccountFenceAction) -> &'static str {
    match action {
        AccountFenceAction::Stop => "stop",
        AccountFenceAction::Admit => "admit",
    }
}

/// What [`transition::raise`] makes of the stored record, and whether the units of the
/// account stop.
fn raised(stored: Stored, raise: &Raise<'_>) -> Option<(Control, bool)> {
    let next = transition::raise(stored, raise.state, raise.stop_units, raise.now_ms)?;
    let written = Control {
        account_id: raise.account_id.to_owned(),
        owner_user_id: raise.owner_user_id.to_owned(),
        provider_id: raise.provider_id.to_owned(),
        state: next.state,
        reason: next.reason,
        until_ms: next.until_ms,
        updated_at_ms: raise.now_ms,
        revision: next.revision,
    };
    let stops = raise.stop_units || written.state.stops_units();
    Some((written, stops))
}

/// The hold of a Claude account after a restore.
const fn held_after_restore<'a>(account: &'a str, owner: &'a str, now_ms: i64) -> Raise<'a> {
    Raise {
        account_id: account,
        owner_user_id: owner,
        provider_id: "claude-code",
        state: (
            AccountState::VerificationRequired,
            claude_hold::RESTORED,
            None,
        ),
        stop_units: false,
        machines: &[],
        now_ms,
    }
}

/// What this start knows about one database file.
#[derive(Clone, Copy)]
struct FileOrigin {
    file: DataFile,
    /// Whether this start observed the file. Otherwise nothing is known of a restore.
    observed: bool,
    /// The epoch of its last restore.
    restored: Option<i64>,
    /// Whether this start should have observed it.
    expected: bool,
}

/// The files that the holds are about.
fn file_origins(origins: &Origins) -> [FileOrigin; 2] {
    [DataFile::Main, DataFile::Ledger].map(|file| {
        let last = origins.last_restore(file);
        FileOrigin {
            file,
            observed: last.is_some(),
            restored: last.flatten(),
            expected: origins.expects(file),
        }
    })
}

/// The restores after which the accounts were held already.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
struct Dealt {
    restores: BTreeMap<String, i64>,
    /// Files that no start could observe, for which they were held once.
    unobserved: BTreeSet<String>,
}

impl Dealt {
    /// Whether the accounts are held now, and what is dealt with then. `None` if
    /// nothing changes.
    fn after(&self, files: &[FileOrigin]) -> Option<(bool, Self)> {
        let hold = files.iter().any(|one| {
            let file = one.file.as_str();
            if one.observed {
                one.restored != self.restores.get(file).copied()
            } else {
                one.expected && !self.unobserved.contains(file)
            }
        });
        let mut next = self.clone();
        for one in files {
            let file = one.file.as_str();
            if !one.observed {
                if one.expected {
                    next.unobserved.insert(file.to_owned());
                }
                continue;
            }
            // A noted file that was observed again loses its note.
            next.unobserved.remove(file);
            match one.restored {
                Some(epoch) => next.restores.insert(file.to_owned(), epoch),
                // This copy knows of no restore.
                None => next.restores.remove(file),
            };
        }
        (hold || next != *self).then_some((hold, next))
    }
}

impl Store {
    /// # Errors
    /// When nobody can say where the holds are. Then every account is held.
    pub(super) async fn decide_by_holds(&self) -> Result<Deciding<'_>> {
        let stay = self.stay::<HoldTables>().await?;
        let unchanged = match stay.home() {
            Some(_) => Some(self.moved.hold_changes.read().await),
            // The lock of the main Store covers both.
            None => None,
        };
        Ok(Deciding {
            _unchanged: unchanged,
            stay,
        })
    }

    async fn change_holds_alone(&self, changing: Changing) -> ledger::Alone {
        let holds = std::sync::Arc::clone(&self.moved.hold_changes);
        ledger::Alone::new(holds.write_owned().await, changing)
    }

    pub async fn account_controls(&self) -> Result<Vec<Control>> {
        holds!(self, controls(), dispatch!(self, account_controls()))
    }

    /// Apply `change`; `None` when its expected revision no longer holds.
    pub async fn set_account_state(&self, change: &StateChange<'_>) -> Result<Option<Control>> {
        holds!(
            self,
            changing,
            change set(change),
            dispatch!(self, set_account_state(change, changing))
        )
    }

    /// Store `control` as it is if the account has no record. The records are
    /// never deleted, so one that was read before and is gone was lost.
    pub async fn put_back_account_control(&self, control: &Control) -> Result<()> {
        holds!(
            self,
            changing,
            change keep_lost(control),
            dispatch!(self, put_back_account_control(control, changing))
        )
    }

    /// The account's current record, read from the store (admission paths
    /// never trust a cached view).
    pub async fn account_control(&self, account_id: &str) -> Result<Option<Control>> {
        holds!(
            self,
            one(account_id),
            dispatch!(self, account_control(account_id))
        )
    }

    /// Apply one automatic transition atomically (see [`Raise`]); `true`
    /// when anything was written.
    pub async fn raise_account_state(&self, raise: &Raise<'_>) -> Result<bool> {
        holds!(
            self,
            changing,
            change raise(raise),
            dispatch!(self, raise_account_state(raise, changing))
        )
    }

    /// Hold every named Claude account if the main Store or the ledger was
    /// restored since this last did so. A file that this start could not observe
    /// counts as restored until that was dealt with once; what happened to it
    /// meanwhile shows when it is observed again. All accounts and what was
    /// dealt with are one transaction. `used` are the accounts of the sessions with their
    /// owners: a restored registry may not know them. Returns the owners of the
    /// accounts that changed.
    pub async fn hold_claude_after_restore(
        &self,
        used: &[(String, String)],
        now_ms: i64,
    ) -> Result<Vec<String>> {
        let files = file_origins(self.origins());
        let changing = self.changing_admission();
        let stay = self.stay::<HoldTables>().await?;
        if let Some(home) = stay.home() {
            let registries = self.registries_of_owners().await?;
            let alone = self.change_holds_alone(changing).await;
            return ledger::hold_restored(home, alone, files, used, registries, now_ms).await;
        }
        dispatch!(
            self,
            hold_claude_after_restore(files, used, now_ms, changing)
        )
    }

    async fn registries_of_owners(&self) -> Result<Vec<(String, String)>> {
        dispatch!(self, account_registries())
    }

    pub async fn account_fences(&self) -> Result<Vec<Fence>> {
        holds!(self, fences(), dispatch!(self, account_fences()))
    }

    /// Record the outcome of one fence attempt; a confirmation applies only
    /// to the same pending operation.
    pub async fn record_account_fence(
        &self,
        fence: &Fence,
        confirmed: bool,
        detail: &str,
        now_ms: i64,
    ) -> Result<bool> {
        holds!(
            self,
            changing,
            change fence_outcome(fence, confirmed, detail, now_ms),
            dispatch!(self, record_account_fence(fence, confirmed, detail, now_ms, changing))
        )
    }

    /// Machines holding a native generation of the account.
    pub async fn account_native_machines(&self, account_id: &str) -> Result<Vec<String>> {
        dispatch!(self, account_native_machines(account_id))
    }

    /// Queue a pending stop fence of control `revision` on each of
    /// `machines` that has no fence of the account yet (a Machine that
    /// gained the account after its stop was written); the number added.
    pub async fn add_missing_stop_fences(
        &self,
        account_id: &str,
        machines: &[String],
        revision: i64,
        now_ms: i64,
    ) -> Result<u64> {
        holds!(
            self,
            changing,
            change add_missing_stops(account_id, machines, revision, now_ms),
            dispatch!(
                self,
                add_missing_stop_fences(account_id, machines, revision, now_ms, changing)
            )
        )
    }
}

/// Which accounts a restore holds, each with its owner.
fn restored_accounts(
    used: &[(String, String)],
    registries: Vec<(String, String)>,
) -> Result<BTreeMap<String, String>> {
    let mut accounts: BTreeMap<_, _> = used.iter().cloned().collect();
    for (owner, value) in registries {
        let registry: Registry =
            serde_json::from_str(&value).context("reading an account registry")?;
        accounts.extend(
            registry
                .accounts
                .into_iter()
                .filter(|account| account.provider_id == "claude-code" && !account.id.is_default())
                .map(|account| (account.id.as_str().to_owned(), owner.clone())),
        );
    }
    Ok(accounts)
}

macro_rules! implementation {
    ($backend:ty, $begin:literal, $db:ty, $connection:ty, $for_share:literal) => {
        /// Whether the holds have left the main Store, or are leaving it.
        async fn holds_left(db: &mut $connection) -> Result<bool> {
            sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM agent_api_operations \
                 WHERE owner_user_id = $1 AND parent_session_id = '' AND operation_id = $2)",
            )
            .bind(MARKS)
            .bind(HoldTables::NAME)
            .fetch_one(db)
            .await
            .context("SELECT whether the holds have moved")
        }

        impl ReadHold for $connection {
            async fn hold(&mut self, account_id: &str) -> Result<StoredHold> {
                if holds_left(self).await? {
                    return Ok(StoredHold(Some(ELSEWHERE.to_owned())));
                }
                let state = sql::query_scalar(
                    "SELECT state FROM provider_account_controls WHERE account_id = $1",
                )
                .bind(account_id)
                .fetch_optional(self)
                .await?;
                Ok(StoredHold(state))
            }

            async fn hold_shared(&mut self, account_id: &str) -> Result<StoredHold> {
                if holds_left(self).await? {
                    return Ok(StoredHold(Some(ELSEWHERE.to_owned())));
                }
                let state = sql::query_scalar(concat!(
                    "SELECT state FROM provider_account_controls WHERE account_id = $1",
                    $for_share
                ))
                .bind(account_id)
                .fetch_optional(self)
                .await?;
                Ok(StoredHold(state))
            }
        }

        async fn write_control(tx: &mut sqlx::Transaction<'_, $db>, control: &Control) -> Result<()> {
            sql::query(
                "INSERT INTO provider_account_controls(account_id, owner_user_id, provider_id, \
                 state, reason, until_ms, updated_at_ms, revision) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                 ON CONFLICT(account_id) DO UPDATE SET state = EXCLUDED.state, \
                 reason = EXCLUDED.reason, until_ms = EXCLUDED.until_ms, \
                 updated_at_ms = EXCLUDED.updated_at_ms, revision = EXCLUDED.revision",
            )
            .bind(&control.account_id)
            .bind(&control.owner_user_id)
            .bind(&control.provider_id)
            .bind(control.state.as_str())
            .bind(&control.reason)
            .bind(control.until_ms)
            .bind(control.updated_at_ms)
            .bind(control.revision)
            .execute(&mut **tx)
            .await
            .context("UPSERT account control")?;
            Ok(())
        }

        /// Replace the account's fence on `machine` with a pending `action`.
        async fn write_fence(
            tx: &mut sqlx::Transaction<'_, $db>,
            account_id: &str,
            machine: &str,
            action: AccountFenceAction,
            revision: i64,
            now_ms: i64,
        ) -> Result<()> {
            sql::query(
                "INSERT INTO provider_account_fences(account_id, machine_id, action, \
                 operation_id, state, detail, updated_at_ms) \
                 VALUES ($1, $2, $3, $4, 'pending', '', $5) \
                 ON CONFLICT(account_id, machine_id) DO UPDATE SET \
                 action = EXCLUDED.action, operation_id = EXCLUDED.operation_id, \
                 state = 'pending', detail = '', updated_at_ms = EXCLUDED.updated_at_ms",
            )
            .bind(account_id)
            .bind(machine)
            .bind(action_name(action))
            .bind(fence_operation_id(account_id, machine, action, revision))
            .bind(now_ms)
            .execute(&mut **tx)
            .await
            .context("UPSERT account fence")?;
            Ok(())
        }

        /// Apply `raise` inside `tx`; `true` when anything was written.
        async fn raise_in(tx: &mut sqlx::Transaction<'_, $db>, raise: &Raise<'_>) -> Result<bool> {
            let current: Option<(String, String, Option<i64>, i64)> = sql::query_as(
                "SELECT state, reason, until_ms, revision FROM provider_account_controls \
                 WHERE account_id = $1",
            )
            .bind(raise.account_id)
            .fetch_optional(&mut **tx)
            .await
            .context("SELECT account control for raise")?;
            let stored = match current {
                Some((state, reason, until_ms, revision)) => Stored {
                    state: AccountState::parse(&state).context("unknown stored account state")?,
                    reason,
                    until_ms,
                    revision,
                },
                None => Stored::NONE,
            };
            // Decided inside the transaction: an owner's block (or any
            // more severe state) written meanwhile is never replaced.
            let Some((written, stops)) = raised(stored, raise) else {
                return Ok(false);
            };
            write_control(tx, &written).await?;
            if stops {
                for machine in raise.machines {
                    write_fence(
                        tx,
                        raise.account_id,
                        machine,
                        AccountFenceAction::Stop,
                        written.revision,
                        raise.now_ms,
                    )
                    .await?;
                }
            }
            Ok(true)
        }

        impl $backend {
            pub(super) async fn account_controls(&self) -> Result<Vec<Control>> {
                let rows: Vec<ControlRow> = sql::query_as(
                    "SELECT account_id, owner_user_id, provider_id, state, reason, until_ms, \
                     updated_at_ms, revision FROM provider_account_controls ORDER BY account_id",
                )
                .fetch_all(&self.pool)
                .await
                .context("SELECT account controls")?;
                rows.into_iter().map(control).collect()
            }

            pub(super) async fn put_back_account_control(&self, control: &Control, changing: Changing) -> Result<()> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "account_controls::put_back_account_control").await.context("begin lost account control")?;
                sql::query(
                    "INSERT INTO provider_account_controls(account_id, owner_user_id, provider_id, \
                     state, reason, until_ms, updated_at_ms, revision) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT(account_id) DO NOTHING",
                )
                .bind(&control.account_id)
                .bind(&control.owner_user_id)
                .bind(&control.provider_id)
                .bind(control.state.as_str())
                .bind(&control.reason)
                .bind(control.until_ms)
                .bind(control.updated_at_ms)
                .bind(control.revision)
                .execute(&mut *tx)
                .await
                .context("INSERT lost account control")?;
                finish::commit(tx, changing).await.context("commit lost account control")
            }

            pub(super) async fn set_account_state(&self, change: &StateChange<'_>, changing: Changing) -> Result<Option<Control>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "account_controls::set_account_state").await.context("begin account state")?;
                let current: Option<i64> = sql::query_scalar(
                    "SELECT revision FROM provider_account_controls WHERE account_id = $1",
                )
                .bind(change.account_id)
                .fetch_optional(&mut *tx)
                .await
                .context("SELECT account control revision")?;
                let Some(next) = transition::replace(
                    current.unwrap_or(Stored::NONE.revision),
                    change.expected_revision,
                    (change.state, change.reason, change.until_ms),
                ) else {
                    return Ok(None);
                };
                let written = Control {
                    account_id: change.account_id.to_owned(),
                    owner_user_id: change.owner_user_id.to_owned(),
                    provider_id: change.provider_id.to_owned(),
                    state: next.state,
                    reason: next.reason,
                    until_ms: next.until_ms,
                    updated_at_ms: change.now_ms,
                    revision: next.revision,
                };
                write_control(&mut tx, &written).await?;
                if let Some((action, machines)) = change.fence {
                    for machine in machines {
                        write_fence(&mut tx, change.account_id, machine, action, next.revision, change.now_ms)
                            .await?;
                    }
                }
                finish::commit(tx, changing).await.context("commit account state")?;
                Ok(Some(written))
            }

            pub(super) async fn account_control(&self, account_id: &str) -> Result<Option<Control>> {
                let row: Option<ControlRow> = sql::query_as(
                    "SELECT account_id, owner_user_id, provider_id, state, reason, until_ms, \
                     updated_at_ms, revision FROM provider_account_controls WHERE account_id = $1",
                )
                .bind(account_id)
                .fetch_optional(&self.pool)
                .await
                .context("SELECT account control")?;
                row.map(control).transpose()
            }

            pub(super) async fn raise_account_state(&self, raise: &Raise<'_>, changing: Changing) -> Result<bool> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "account_controls::raise_account_state").await.context("begin account raise")?;
                let written = raise_in(&mut tx, raise).await?;
                if written {
                    finish::commit(tx, changing).await.context("commit account raise")?;
                }
                Ok(written)
            }

            pub(super) async fn hold_claude_after_restore(
                &self,
                files: [FileOrigin; 2],
                used: &[(String, String)],
                now_ms: i64,
                changing: Changing,
            ) -> Result<Vec<String>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "account_controls::hold_claude_after_restore").await.context("begin hold after a restore")?;
                let restores: Vec<(String, i64)> =
                    sql::query_as("SELECT file, epoch FROM provider_account_restores")
                        .fetch_all(&mut *tx)
                        .await
                        .context("SELECT the restores dealt with")?;
                let unobserved: Vec<String> =
                    sql::query_scalar("SELECT file FROM provider_account_unobserved_files")
                        .fetch_all(&mut *tx)
                        .await
                        .context("SELECT the unobserved files dealt with")?;
                let dealt = Dealt {
                    restores: restores.into_iter().collect(),
                    unobserved: unobserved.into_iter().collect(),
                };
                let Some((hold, _)) = dealt.after(&files) else {
                    return Ok(Vec::new());
                };
                let registries = sql::query_as(
                    "SELECT owner_user_id, value FROM provider_account_registries",
                )
                .fetch_all(&mut *tx)
                .await
                .context("SELECT account registries")?;
                let mut changed = Vec::new();
                let accounts = if hold {
                    restored_accounts(used, registries)?
                } else {
                    BTreeMap::new()
                };
                for (account, owner) in accounts {
                    let raise = held_after_restore(&account, &owner, now_ms);
                    if raise_in(&mut tx, &raise).await? {
                        changed.push(owner);
                    }
                }
                for one in files {
                    let file = one.file;
                    if !one.observed {
                        if one.expected {
                            sql::query(
                                "INSERT INTO provider_account_unobserved_files(file) VALUES ($1) \
                                 ON CONFLICT(file) DO NOTHING",
                            )
                            .bind(file.as_str())
                            .execute(&mut *tx)
                            .await
                            .context("INSERT the unobserved file dealt with")?;
                        }
                        continue;
                    }
                    sql::query("DELETE FROM provider_account_unobserved_files WHERE file = $1")
                        .bind(file.as_str())
                        .execute(&mut *tx)
                        .await
                        .context("DELETE the unobserved file dealt with")?;
                    if let Some(epoch) = one.restored {
                        sql::query(
                            "INSERT INTO provider_account_restores(file, epoch) VALUES ($1, $2) \
                             ON CONFLICT(file) DO UPDATE SET epoch = EXCLUDED.epoch",
                        )
                        .bind(file.as_str())
                        .bind(epoch)
                        .execute(&mut *tx)
                        .await
                        .context("UPSERT the restore dealt with")?;
                    } else {
                        // This copy knows of no restore.
                        sql::query("DELETE FROM provider_account_restores WHERE file = $1")
                            .bind(file.as_str())
                            .execute(&mut *tx)
                            .await
                            .context("DELETE the restore dealt with")?;
                    }
                }
                finish::commit(tx, changing).await.context("commit hold after a restore")?;
                Ok(changed)
            }

            /// Each owner with the registry as it is stored.
            pub(super) async fn account_registries(&self) -> Result<Vec<(String, String)>> {
                sql::query_as("SELECT owner_user_id, value FROM provider_account_registries")
                    .fetch_all(&self.pool)
                    .await
                    .context("SELECT account registries")
            }

            pub(super) async fn account_fences(&self) -> Result<Vec<Fence>> {
                let rows: Vec<FenceRow> = sql::query_as(
                    "SELECT account_id, machine_id, action, operation_id, state, detail, \
                     updated_at_ms FROM provider_account_fences ORDER BY account_id, machine_id",
                )
                .fetch_all(&self.pool)
                .await
                .context("SELECT account fences")?;
                rows.into_iter().map(fence).collect()
            }

            pub(super) async fn record_account_fence(
                &self,
                fence: &Fence,
                confirmed: bool,
                detail: &str,
                now_ms: i64,
                changing: Changing,
            ) -> Result<bool> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "account_controls::record_account_fence").await.context("begin account fence")?;
                let result = sql::query(
                    "UPDATE provider_account_fences SET state = $4, detail = $5, updated_at_ms = $6 \
                     WHERE account_id = $1 AND machine_id = $2 AND operation_id = $3 \
                     AND state = 'pending'",
                )
                .bind(&fence.account_id)
                .bind(&fence.machine_id)
                .bind(&fence.operation_id)
                .bind(if confirmed { "confirmed" } else { "pending" })
                .bind(bounded(detail, 512))
                .bind(now_ms)
                .execute(&mut *tx)
                .await
                .context("UPDATE account fence")?;
                finish::commit(tx, changing).await.context("commit account fence")?;
                Ok(result.rows_affected() == 1)
            }

            pub(super) async fn add_missing_stop_fences(
                &self,
                account_id: &str,
                machines: &[String],
                revision: i64,
                now_ms: i64,
                changing: Changing,
            ) -> Result<u64> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "account_controls::add_missing_stop_fences").await.context("begin missing account fences")?;
                let mut added = 0;
                for machine in machines {
                    let action = AccountFenceAction::Stop;
                    let result = sql::query(
                        "INSERT INTO provider_account_fences(account_id, machine_id, action, \
                         operation_id, state, detail, updated_at_ms) \
                         VALUES ($1, $2, $3, $4, 'pending', '', $5) \
                         ON CONFLICT(account_id, machine_id) DO NOTHING",
                    )
                    .bind(account_id)
                    .bind(machine)
                    .bind(action_name(action))
                    .bind(fence_operation_id(account_id, machine, action, revision))
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await
                    .context("INSERT missing account fence")?;
                    added += result.rows_affected();
                }
                finish::commit(tx, changing).await.context("commit missing account fences")?;
                Ok(added)
            }

            pub(super) async fn account_native_machines(&self, account_id: &str) -> Result<Vec<String>> {
                sql::query_scalar(
                    "SELECT DISTINCT machine_id FROM provider_native_generations \
                     WHERE account_id = $1 ORDER BY machine_id",
                )
                .bind(account_id)
                .fetch_all(&self.pool)
                .await
                .context("SELECT account native Machines")
            }
        }
    };
}

mod postgres {
    use super::*;
    implementation!(
        PostgresStorage,
        "BEGIN",
        sqlx::Postgres,
        sqlx::PgConnection,
        " FOR SHARE"
    );
}
mod sqlite {
    use super::*;
    implementation!(
        SqliteStorage,
        "BEGIN IMMEDIATE",
        sqlx::Sqlite,
        sqlx::SqliteConnection,
        ""
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_state_opens_nothing() {
        let hold = |state: &str| StoredHold(Some(state.to_owned()));
        assert_eq!(hold("made_up").refuses_units().as_deref(), Some("made_up"));
        assert!(hold("made_up").blocked().is_err());
        for state in AccountState::ALL {
            let refused = hold(state.as_str()).refuses_units().is_some();
            assert_eq!(refused, state.stops_units());
            let blocked = hold(state.as_str()).blocked().unwrap();
            assert_eq!(blocked, state == AccountState::Blocked);
        }
    }
}
