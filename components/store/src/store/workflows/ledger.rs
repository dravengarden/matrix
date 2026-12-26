//! Compatibility with the original WORK generation. Keep the installed schema
//! and the account and capacity readers. Never discard a legacy run on either move.
use anyhow::{Result, bail, ensure};
use rusqlite::params;

use super::Load;
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{Back, Domain, Place, Table},
        observed_sql as sql,
    },
};

pub struct WorkflowTables;

impl CoreTables for WorkflowTables {
    const NAME: &'static str = "workflows";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_workflows_runs(
            workflow TEXT PRIMARY KEY,
            parent TEXT NOT NULL,
            operation TEXT NOT NULL,
            account TEXT NOT NULL,
            machine TEXT NOT NULL,
            -- It runs, or its cleanup is not confirmed.
            held INTEGER NOT NULL,
            -- Its Machine may forget it, and has not yet.
            purgeable INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            finished_at_ms INTEGER,
            entry TEXT NOT NULL,
            -- Given at the start, large, and never changed.
            trajectory TEXT NOT NULL,
            definitions TEXT NOT NULL,
            UNIQUE(parent, operation)
        ) STRICT;
        CREATE INDEX core_workflows_runs_held ON core_workflows_runs(machine) WHERE held;
        CREATE INDEX core_workflows_runs_purgeable
            ON core_workflows_runs(finished_at_ms, workflow) WHERE purgeable;
        CREATE TABLE core_workflows_agents(
            agent TEXT PRIMARY KEY,
            workflow TEXT NOT NULL,
            position INTEGER NOT NULL,
            session TEXT NOT NULL UNIQUE,
            created_by TEXT NOT NULL,
            account TEXT NOT NULL,
            machine TEXT NOT NULL,
            works INTEGER NOT NULL,
            held INTEGER NOT NULL,
            progresses INTEGER NOT NULL,
            entry TEXT NOT NULL,
            UNIQUE(workflow, position),
            UNIQUE(workflow, created_by)
        ) STRICT;
        CREATE INDEX core_workflows_agents_held ON core_workflows_agents(machine) WHERE held;
        CREATE TABLE core_workflows_receipts(
            workflow TEXT NOT NULL,
            rpc TEXT NOT NULL,
            pending INTEGER NOT NULL,
            entry TEXT NOT NULL,
            PRIMARY KEY(workflow, rpc)
        ) STRICT;
        CREATE INDEX core_workflows_receipts_pending
            ON core_workflows_receipts(workflow) WHERE pending;
        CREATE TABLE core_workflows_events(
            workflow TEXT NOT NULL,
            seq INTEGER NOT NULL,
            entry TEXT NOT NULL,
            PRIMARY KEY(workflow, seq)
        ) STRICT;
        -- Present once this ledger, and not the main Store, has the workflows.
        CREATE TABLE core_workflows_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            -- Of the move that brought them, as in the mark of the main Store.
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
    "];
}

type Tx<'a> = CoreTx<'a, WorkflowTables>;

fn names(db: &Connection, sql: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(sql)?;
    let rows = query.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether a workflow or an agent of this account runs, or is not cleaned up.
///
/// # Errors
/// When the ledger cannot be read.
pub fn holds_account(db: &Connection, account: &str) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM core_workflows_runs WHERE account=?1 AND held)
                   OR EXISTS(SELECT 1 FROM core_workflows_agents WHERE account=?1 AND held)";
    Ok(db.query_row(sql, [account], |row| row.get(0))?)
}

/// The sessions of all agents.
///
/// # Errors
/// When the ledger cannot be read.
pub fn agent_sessions(db: &Connection) -> Result<Vec<String>> {
    names(db, "SELECT session FROM core_workflows_agents")
}

/// The agents of all workflows on a Machine.
///
/// # Errors
/// When the ledger cannot be read.
pub fn load(db: &Connection, machine: &str) -> Result<Load> {
    Ok(db.query_row(
        "SELECT coalesce(sum(works),0), count(*), coalesce(max(progresses),0)
         FROM core_workflows_agents WHERE machine=? AND held",
        [machine],
        |row| {
            Ok(Load {
                active: row.get(0)?,
                total: row.get(1)?,
                progressing: row.get(2)?,
            })
        },
    )?)
}

impl Domain for WorkflowTables {
    const FORMAT: u32 = ledger_format::WORK;
    const REPEATS: bool = true;
    const TOGETHER: &'static [&'static str] = &crate::store::notices::moving::WORK;
    type Rows = ();

    fn main_tables() -> Vec<String> {
        FENCED.map(Into::into).into()
    }

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.workflows
    }

    async fn read_main(store: &Store) -> Result<()> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only SQLite work can move")
        };
        for table in FENCED.into_iter().chain(["workflow_notices"]) {
            let query = format!("SELECT EXISTS(SELECT 1 FROM {table})");
            let found: bool = sql::query_scalar(&query).fetch_one(&db.pool).await?;
            ensure!(!found, "retired workflows have rows in {table}");
        }
        Ok(())
    }

    fn read(db: &Connection) -> Result<()> {
        let query = "SELECT EXISTS(SELECT 1 FROM core_workflows_runs)
            OR EXISTS(SELECT 1 FROM core_workflows_agents)
            OR EXISTS(SELECT 1 FROM core_workflows_receipts)
            OR EXISTS(SELECT 1 FROM core_workflows_events)";
        let found: bool = db.query_row(query, [], |row| row.get(0))?;
        ensure!(!found, "retired workflows have rows in the ledger");
        Ok(())
    }

    fn write(tx: &Tx<'_>, (): &(), at_ms: i64) -> Result<()> {
        tx.execute(
            "INSERT INTO core_workflows_moved(singleton,at_ms) VALUES(1,?)",
            params![at_ms],
        )?;
        Ok(())
    }
}

impl Back for WorkflowTables {
    const TABLES: &'static [&'static str] = &[
        "core_workflows_runs",
        "core_workflows_agents",
        "core_workflows_receipts",
        "core_workflows_events",
        "core_workflows_moved",
    ];

    fn for_main(db: &Connection) -> Result<()> {
        Self::read(db)
    }

    fn tables((): &()) -> Result<Vec<Table>> {
        Ok(Vec::new())
    }
}

/// From the mark on, these rows of the main Store do not change any more. They
/// can still be deleted with their session.
pub(in crate::store) const FENCED: [&str; 4] = [
    "workflows",
    "workflow_events",
    "workflow_agents",
    "workflow_rpc_receipts",
];
