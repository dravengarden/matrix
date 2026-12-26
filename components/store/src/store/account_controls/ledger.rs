//! The holds of the accounts, the fences owed to their Machines and the restores
//! dealt with, in the Home ledger. Core writes them itself, each change in one commit.
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use rusqlite::{OptionalExtension as _, Params, Row as Found, params};

use super::{
    ControlRow, Dealt, FenceRow, FileOrigin, Raise, StoredHold, action_name, control, fence,
    held_after_restore, raised, restored_accounts,
};
use crate::{
    account_controls::{
        Control, Fence, fence_operation_id,
        transition::{self, Stored, bounded},
    },
    actor_ledger::{Connection, CoreTables, CoreTx},
    ledger_format,
    provider_account::AccountFenceAction,
    store::{
        StorageBackend, Store,
        ledger_place::{ConnectedReturn, Domain, Home, Place, Settle},
        observed_sql as sql,
    },
};

mod settle;

pub(in crate::store) struct HoldTables;

impl CoreTables for HoldTables {
    const NAME: &'static str = "holds";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_holds_controls(
            account_id TEXT PRIMARY KEY CHECK(length(account_id) BETWEEN 1 AND 64),
            owner_user_id TEXT NOT NULL,
            provider_id TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('ok','verification_required',
                'location_unsupported','rate_limited','suspended','blocked',
                'unknown_refusal','needs_attention')),
            reason TEXT NOT NULL CHECK(length(reason)<=256),
            until_ms INTEGER,
            updated_at_ms INTEGER NOT NULL,
            revision INTEGER NOT NULL CHECK(revision>=1)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE core_holds_fences(
            account_id TEXT NOT NULL CHECK(length(account_id) BETWEEN 1 AND 64),
            machine_id TEXT NOT NULL,
            action TEXT NOT NULL CHECK(action IN ('stop','admit')),
            operation_id TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('pending','confirmed')),
            detail TEXT NOT NULL CHECK(length(detail)<=512),
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY(account_id,machine_id)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE core_holds_restores(
            file TEXT PRIMARY KEY CHECK(file IN ('main','ledger')),
            epoch INTEGER NOT NULL
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE core_holds_unobserved(
            file TEXT PRIMARY KEY CHECK(file IN ('main','ledger'))
        ) STRICT, WITHOUT ROWID;
        -- Present once this ledger, and not the main Store, has them.
        CREATE TABLE core_holds_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            entries INTEGER NOT NULL,
            at_ms INTEGER NOT NULL,
            -- Of the move that brought them. The mark in the main Store has the same.
            generation TEXT NOT NULL DEFAULT '',
            -- The last restore of this file that somebody has dealt with.
            restored INTEGER
        ) STRICT;
    "];
}

const CONTROL: &str =
    "account_id,owner_user_id,provider_id,state,reason,until_ms,updated_at_ms,revision";
const FENCE: &str = "account_id,machine_id,action,operation_id,state,detail,updated_at_ms";

/// As stored. A state that this release does not know fails the move.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(in crate::store) struct Rows {
    controls: Vec<ControlRow>,
    fences: Vec<FenceRow>,
    dealt: Dealt,
}

type Tx<'a> = CoreTx<'a, HoldTables>;

fn all<T>(
    db: &Connection,
    query: &str,
    values: impl Params,
    row: impl FnMut(&Found<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut query = db.prepare_cached(query)?;
    let rows = query.query_map(values, row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn control_row(row: &Found<'_>) -> rusqlite::Result<ControlRow> {
    row.try_into()
}

fn fence_row(row: &Found<'_>) -> rusqlite::Result<FenceRow> {
    row.try_into()
}

fn read_controls(db: &Connection) -> Result<Vec<ControlRow>> {
    let query = format!("SELECT {CONTROL} FROM core_holds_controls ORDER BY account_id");
    all(db, &query, [], control_row)
}

fn read_fences(db: &Connection) -> Result<Vec<FenceRow>> {
    let query = format!("SELECT {FENCE} FROM core_holds_fences ORDER BY account_id,machine_id");
    all(db, &query, [], fence_row)
}

fn read_dealt(db: &Connection) -> Result<Dealt> {
    let restores = "SELECT file,epoch FROM core_holds_restores";
    let unobserved = "SELECT file FROM core_holds_unobserved";
    Ok(Dealt {
        restores: all(db, restores, [], |row| Ok((row.get(0)?, row.get(1)?)))?
            .into_iter()
            .collect(),
        unobserved: all(db, unobserved, [], |row| row.get(0))?
            .into_iter()
            .collect(),
    })
}

fn write_control(tx: &Tx<'_>, row: &ControlRow) -> Result<()> {
    tx.prepare_cached(&format!(
        "INSERT INTO core_holds_controls({CONTROL}) VALUES(?,?,?,?,?,?,?,?)
         ON CONFLICT(account_id) DO UPDATE SET state=excluded.state,reason=excluded.reason,
             until_ms=excluded.until_ms,updated_at_ms=excluded.updated_at_ms,
             revision=excluded.revision"
    ))?
    .execute(params![
        row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7
    ])
    .context("store an account control")?;
    Ok(())
}

fn stored_row(control: &Control) -> ControlRow {
    (
        control.account_id.clone(),
        control.owner_user_id.clone(),
        control.provider_id.clone(),
        control.state.as_str().to_owned(),
        control.reason.clone(),
        control.until_ms,
        control.updated_at_ms,
        control.revision,
    )
}

fn found(db: &Connection, account: &str) -> Result<Option<Control>> {
    let query = format!("SELECT {CONTROL} FROM core_holds_controls WHERE account_id=?");
    let row = db
        .query_row(&query, [account], control_row)
        .optional()
        .context("read an account control")?;
    row.map(control).transpose()
}

/// Replace the fence of the account on `machine` with a pending `action`.
fn write_fence(
    tx: &Tx<'_>,
    (account, revision): (&str, i64),
    machine: &str,
    action: AccountFenceAction,
    now_ms: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_holds_fences VALUES(?,?,?,?,'pending','',?)
         ON CONFLICT(account_id,machine_id) DO UPDATE SET action=excluded.action,
             operation_id=excluded.operation_id,state='pending',detail='',
             updated_at_ms=excluded.updated_at_ms",
        params![
            account,
            machine,
            action_name(action),
            fence_operation_id(account, machine, action, revision),
            now_ms
        ],
    )
    .context("store an account fence")?;
    Ok(())
}

/// Decided in the commit: a block, or any more severe state, that was written
/// meanwhile is never replaced.
fn raise_in(tx: &Tx<'_>, raise: &Raise<'_>) -> Result<bool> {
    let stored = found(tx, raise.account_id)?.map_or(Stored::NONE, |control| Stored {
        state: control.state,
        reason: control.reason,
        until_ms: control.until_ms,
        revision: control.revision,
    });
    let Some((written, stops)) = raised(stored, raise) else {
        return Ok(false);
    };
    write_control(tx, &stored_row(&written))?;
    if stops {
        let account = (raise.account_id, written.revision);
        for machine in raise.machines {
            write_fence(tx, account, machine, AccountFenceAction::Stop, raise.now_ms)?;
        }
    }
    Ok(true)
}

fn insert_fences(tx: &Tx<'_>, rows: &Rows) -> Result<()> {
    for row in &rows.fences {
        tx.execute(
            "INSERT INTO core_holds_fences VALUES(?,?,?,?,?,?,?)",
            params![row.0, row.1, row.2, row.3, row.4, row.5, row.6],
        )?;
    }
    Ok(())
}

impl ConnectedReturn for HoldTables {
    fn returning(main: &Rows, home: Rows) -> Result<Rows> {
        settle::returning(main, home)
    }

    fn strengthen(tx: &Tx<'_>, rows: &Rows) -> Result<()> {
        for row in &rows.controls {
            write_control(tx, row)?;
        }
        tx.execute("DELETE FROM core_holds_fences", [])?;
        insert_fences(tx, rows)?;
        tx.execute(
            "UPDATE core_holds_moved SET entries=? WHERE singleton=1",
            [rows.controls.len()],
        )?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("inside strengthened holds")?;
        Ok(())
    }

    async fn collect(db: &mut sqlx::SqliteConnection) -> Result<Rows> {
        let controls =
            format!("SELECT {CONTROL} FROM provider_account_controls ORDER BY account_id");
        let fences =
            format!("SELECT {FENCE} FROM provider_account_fences ORDER BY account_id,machine_id");
        let controls = sql::query_as(&controls).fetch_all(&mut *db).await?;
        let fences = sql::query_as(&fences).fetch_all(&mut *db).await?;
        let restores: Vec<(String, i64)> =
            sql::query_as("SELECT file,epoch FROM provider_account_restores")
                .fetch_all(&mut *db)
                .await?;
        let unobserved: Vec<String> =
            sql::query_scalar("SELECT file FROM provider_account_unobserved_files")
                .fetch_all(&mut *db)
                .await?;
        Ok(Rows {
            controls,
            fences,
            dealt: Dealt {
                restores: restores.into_iter().collect(),
                unobserved: unobserved.into_iter().collect(),
            },
        })
    }

    async fn replace(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        Self::change_main(db, rows).await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("returned hold rows")?;
        // These observations describe the authoritative file. A stale
        // acknowledgement must not suppress the next restore check.
        sql::query("DELETE FROM provider_account_restores")
            .execute(&mut *db)
            .await?;
        sql::query("DELETE FROM provider_account_unobserved_files")
            .execute(&mut *db)
            .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("return observations cleared")?;
        for (file, epoch) in &rows.dealt.restores {
            sql::query("INSERT INTO provider_account_restores(file,epoch) VALUES($1,$2)")
                .bind(file)
                .bind(epoch)
                .execute(&mut *db)
                .await?;
            #[cfg(test)]
            crate::store::preferences::faults::hit("return restore written")?;
        }
        for file in &rows.dealt.unobserved {
            sql::query("INSERT INTO provider_account_unobserved_files(file) VALUES($1)")
                .bind(file)
                .execute(&mut *db)
                .await?;
            #[cfg(test)]
            crate::store::preferences::faults::hit("return unknown written")?;
        }
        Ok(())
    }
}

impl Store {
    /// Return the holds and owed fences from the connected Home.
    ///
    /// # Errors
    /// Ownership or the combined state cannot be established.
    pub async fn return_holds(&self) -> Result<()> {
        self.return_connected::<HoldTables>().await
    }
}

impl Domain for HoldTables {
    const FORMAT: u32 = ledger_format::HOLDS;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &FENCED;
    const COMMAND: &'static str = "matrix operator home-domains";
    const COPY_IN_DOUBT: bool = true;
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.holds
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("the ledger takes holds only from SQLite")
        };
        // One transaction, so that a hold and its fences are of the same commit.
        let mut tx = sql::begin(&db.pool).await?;
        let rows = Self::collect(&mut tx).await?;
        sql::rollback(tx).await?;
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Rows> {
        Ok(Rows {
            controls: read_controls(db)?,
            fences: read_fences(db)?,
            dealt: read_dealt(db)?,
        })
    }

    fn write(tx: &Tx<'_>, rows: &Rows, at_ms: i64) -> Result<()> {
        for row in &rows.controls {
            write_control(tx, row)?;
        }
        insert_fences(tx, rows)?;
        write_dealt(tx, &rows.dealt)?;
        tx.execute(
            "INSERT INTO core_holds_moved(singleton,entries,at_ms) VALUES(1,?,?)",
            params![rows.controls.len(), at_ms],
        )?;
        Ok(())
    }
}

/// Make the ledger have exactly these notes.
fn write_dealt(tx: &Tx<'_>, dealt: &Dealt) -> Result<()> {
    tx.execute("DELETE FROM core_holds_restores", [])?;
    tx.execute("DELETE FROM core_holds_unobserved", [])?;
    for (file, epoch) in &dealt.restores {
        tx.execute(
            "INSERT INTO core_holds_restores VALUES(?,?)",
            params![file, epoch],
        )?;
    }
    for file in &dealt.unobserved {
        tx.execute("INSERT INTO core_holds_unobserved VALUES(?)", [file])?;
    }
    Ok(())
}

pub(super) async fn controls(home: &Arc<Home>) -> Result<Vec<Control>> {
    let rows = home.read::<HoldTables, _>(read_controls).await?;
    rows.into_iter().map(control).collect()
}

pub(super) async fn one(home: &Arc<Home>, account: &str) -> Result<Option<Control>> {
    let account = account.to_owned();
    home.read::<HoldTables, _>(move |db| found(db, &account))
        .await
}

pub(super) async fn hold(home: &Arc<Home>, account: &str) -> Result<StoredHold> {
    let account = account.to_owned();
    let state = home.read::<HoldTables, _>(move |db| {
        let query = "SELECT state FROM core_holds_controls WHERE account_id=?";
        Ok(db
            .query_row(query, [account], |row| row.get(0))
            .optional()?)
    });
    state.await.map(StoredHold)
}

pub(super) async fn fences(home: &Arc<Home>) -> Result<Vec<Fence>> {
    let rows = home.read::<HoldTables, _>(read_fences).await?;
    rows.into_iter().map(fence).collect()
}

pub(super) async fn keep_lost(home: &Arc<Home>, control: &Control) -> Result<()> {
    let row = stored_row(control);
    home.write::<HoldTables, _>(move |tx| {
        tx.execute(
            &format!(
                "INSERT INTO core_holds_controls({CONTROL}) VALUES(?,?,?,?,?,?,?,?)
                 ON CONFLICT(account_id) DO NOTHING"
            ),
            params![row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7],
        )?;
        Ok(())
    })
    .await
}

pub(super) async fn set(
    home: &Arc<Home>,
    change: &super::StateChange<'_>,
) -> Result<Option<Control>> {
    let [account_id, owner_user_id, provider_id, reason] = [
        change.account_id,
        change.owner_user_id,
        change.provider_id,
        change.reason,
    ]
    .map(ToOwned::to_owned);
    let (state, until_ms, now_ms) = (change.state, change.until_ms, change.now_ms);
    let expected = change.expected_revision;
    let fence = change.fence.map(|(action, on)| (action, on.to_vec()));
    home.write::<HoldTables, _>(move |tx| {
        let current: Option<i64> = tx
            .query_row(
                "SELECT revision FROM core_holds_controls WHERE account_id=?",
                [&account_id],
                |row| row.get(0),
            )
            .optional()?;
        let current = current.unwrap_or(Stored::NONE.revision);
        let Some(next) = transition::replace(current, expected, (state, &reason, until_ms)) else {
            return Ok(None);
        };
        let written = Control {
            account_id,
            owner_user_id,
            provider_id,
            state: next.state,
            reason: next.reason,
            until_ms: next.until_ms,
            updated_at_ms: now_ms,
            revision: next.revision,
        };
        write_control(tx, &stored_row(&written))?;
        if let Some((action, machines)) = fence {
            let account = (written.account_id.as_str(), written.revision);
            for machine in &machines {
                write_fence(tx, account, machine, action, now_ms)?;
            }
        }
        Ok(Some(written))
    })
    .await
}

pub(super) async fn raise(home: &Arc<Home>, raise: &Raise<'_>) -> Result<bool> {
    let [account, owner, provider] =
        [raise.account_id, raise.owner_user_id, raise.provider_id].map(ToOwned::to_owned);
    let (state, reason, until_ms) = raise.state;
    let (reason, machines) = (reason.to_owned(), raise.machines.to_vec());
    let (stop_units, now_ms) = (raise.stop_units, raise.now_ms);
    home.write::<HoldTables, _>(move |tx| {
        let raise = Raise {
            account_id: &account,
            owner_user_id: &owner,
            provider_id: &provider,
            state: (state, &reason, until_ms),
            stop_units,
            machines: &machines,
            now_ms,
        };
        raise_in(tx, &raise)
    })
    .await
}

/// `registries` are those of the main Store, with their owners.
pub(super) async fn hold_restored(
    home: &Arc<Home>,
    files: [FileOrigin; 2],
    used: &[(String, String)],
    registries: Vec<(String, String)>,
    now_ms: i64,
) -> Result<Vec<String>> {
    let used = used.to_vec();
    home.write::<HoldTables, _>(move |tx| {
        let dealt = read_dealt(tx)?;
        let Some((hold, next)) = dealt.after(&files) else {
            return Ok(Vec::new());
        };
        let mut changed = Vec::new();
        if hold {
            for (account, owner) in restored_accounts(&used, registries)? {
                if raise_in(tx, &held_after_restore(&account, &owner, now_ms))? {
                    changed.push(owner);
                }
            }
        }
        write_dealt(tx, &next)?;
        Ok(changed)
    })
    .await
}

pub(super) async fn fence_outcome(
    home: &Arc<Home>,
    fence: &Fence,
    confirmed: bool,
    detail: &str,
    now_ms: i64,
) -> Result<bool> {
    let texts = [
        if confirmed { "confirmed" } else { "pending" },
        &bounded(detail, 512),
        &fence.account_id,
        &fence.machine_id,
        &fence.operation_id,
    ]
    .map(ToOwned::to_owned);
    home.write::<HoldTables, _>(move |tx| {
        let [state, detail, account, machine, operation] = texts;
        let changed = tx.execute(
            "UPDATE core_holds_fences SET state=?,detail=?,updated_at_ms=?
             WHERE account_id=? AND machine_id=? AND operation_id=? AND state='pending'",
            params![state, detail, now_ms, account, machine, operation],
        )?;
        Ok(changed == 1)
    })
    .await
}

pub(super) async fn add_missing_stops(
    home: &Arc<Home>,
    account: &str,
    machines: &[String],
    revision: i64,
    now_ms: i64,
) -> Result<u64> {
    let (account, machines) = (account.to_owned(), machines.to_vec());
    home.write::<HoldTables, _>(move |tx| {
        let stop = AccountFenceAction::Stop;
        let mut added = 0;
        for machine in &machines {
            added += tx.execute(
                "INSERT INTO core_holds_fences VALUES(?,?,?,?,'pending','',?)
                 ON CONFLICT(account_id,machine_id) DO NOTHING",
                params![
                    account,
                    machine,
                    action_name(stop),
                    fence_operation_id(&account, machine, stop, revision),
                    now_ms
                ],
            )?;
        }
        Ok(u64::try_from(added)?)
    })
    .await
}

/// The tables of the main Store that nobody changes once the holds have left.
const FENCED: [&str; 4] = [
    "provider_account_controls",
    "provider_account_fences",
    "provider_account_restores",
    "provider_account_unobserved_files",
];

/// Everything that a release needs to serve the holds from the ledger. No start calls
/// it yet, and no release can move them.
#[cfg(any(test, feature = "test-support"))]
impl Store {
    /// Unlike `locate_new_domain`, a ledger that cannot be read closes the accounts,
    /// also if no release could have moved the holds.
    ///
    /// # Errors
    /// When the main Store cannot be read. Then nothing is known of any hold.
    pub async fn locate_holds(&self, home: Option<std::path::PathBuf>) -> Result<()> {
        self.locate_domain::<HoldTables>(home).await
    }

    /// # Errors
    /// When the ledger cannot be read or extended.
    pub async fn connect_holds(&self, ledger: &crate::actor_ledger::Ledger) -> Result<()> {
        self.connect_returning::<HoldTables>(ledger).await
    }

    pub async fn holds_place(&self) -> crate::store::DomainPlace {
        self.place_of::<HoldTables>().await
    }

    /// The move of a later release. From its mark on, the main Store refuses every
    /// change of the old rows, also by another process. A hold that is taken meanwhile
    /// waits, and is stored where the move left the others.
    ///
    /// # Errors
    /// `rollback_release_unverified` while the host may activate a release that cannot
    /// read the format, and when the move failed.
    pub async fn move_holds(
        &self,
        home: &std::path::Path,
        ledger: &crate::actor_ledger::Ledger,
        floor: &std::path::Path,
    ) -> Result<()> {
        const WRITES: &[u32] = &[ledger_format::HOLDS];
        crate::store::ledger_place::may_move::<HoldTables>(floor, WRITES)?;
        self.fence_moved::<HoldTables>(&FENCED, &["INSERT", "UPDATE", "DELETE"])
            .await?;
        self.move_domain::<HoldTables>(home, ledger, floor, WRITES)
            .await
    }
}
