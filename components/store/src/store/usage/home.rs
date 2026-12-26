//! Usage moves only at a stopped boundary, with Machine changes excluded.
//! Keep `SQLite` integers as integers (including flags) and SQL NULL as JSON null.
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde_json::{Value, json};

use super::sqlite::PROVIDER_USAGE_COLUMNS;
use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger, WriteClass},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{self, Back, Domain, DomainPlace, Place, Table},
        machines::ledger::MachineTables,
        observed_sql as sql,
    },
};

pub(in crate::store) mod access;
mod moving;
mod settle;
#[cfg(test)]
mod tests;

pub(in crate::store) struct Usage;

const EVENTS: &str = "provider_usage_events";
const PRODUCERS: &str = "provider_usage_producers";
const EXECUTION: &str = "usage_execution_machines";
const TABLES: [&str; 3] = [EVENTS, PRODUCERS, EXECUTION];
const PRODUCER_COLUMNS: &str = "machine_id, producer_id, provider, account_fingerprint, agent, last_sequence, last_occurred_at_ms, last_received_at_ms";

impl CoreTables for Usage {
    const NAME: &'static str = "usage";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_usage_events(
            machine_id TEXT NOT NULL, producer_id TEXT NOT NULL, sequence INTEGER NOT NULL,
            body TEXT NOT NULL CHECK(json_valid(body)),
            PRIMARY KEY(machine_id,producer_id,sequence)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE core_usage_producers(
            machine_id TEXT NOT NULL, producer_id TEXT NOT NULL,
            body TEXT NOT NULL CHECK(json_valid(body)),
            PRIMARY KEY(machine_id,producer_id)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE core_usage_execution(
            account TEXT PRIMARY KEY, machine_id TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_usage_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL, restored INTEGER, generation TEXT NOT NULL DEFAULT '',
            machines TEXT NOT NULL,
            FOREIGN KEY(singleton) REFERENCES core_machines_moved(singleton)
                DEFERRABLE INITIALLY DEFERRED
        ) STRICT;
        CREATE TABLE core_usage_witness(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            returned TEXT NOT NULL
        ) STRICT;
    "];
}

#[derive(Clone, PartialEq, serde::Serialize)]
pub(in crate::store) struct Rows {
    events: Vec<Value>,
    producers: Vec<Value>,
    execution: Vec<Value>,
}

fn body(columns: &str) -> String {
    let pairs = columns
        .split(',')
        .map(str::trim)
        .map(|name| format!("'{name}',{name}"));
    format!("json_object({})", pairs.collect::<Vec<_>>().join(","))
}

async fn main_rows(
    pool: &sqlx::SqlitePool,
    table: &str,
    columns: &str,
    order: &str,
) -> Result<Vec<Value>> {
    let names: Vec<String> = sql::query_scalar("SELECT name FROM pragma_table_info($1)")
        .bind(table)
        .fetch_all(pool)
        .await?;
    ensure!(
        names.len() == columns.split(',').count()
            && columns
                .split(',')
                .all(|c| names.iter().any(|name| name == c.trim())),
        "unexpected columns in {table}"
    );
    let query = format!("SELECT {} FROM {table} ORDER BY {order}", body(columns));
    let rows: Vec<String> = sql::query_scalar(&query).fetch_all(pool).await?;
    rows.iter()
        .map(|row| Ok(serde_json::from_str(row)?))
        .collect()
}

fn bodies(db: &Connection, query: &str) -> Result<Vec<Value>> {
    let mut statement = db.prepare(query)?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

fn insert_usage_event_row(db: &Connection, row: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO core_usage_events VALUES (?1,?2,?3,?4)
        ON CONFLICT(machine_id,producer_id,sequence) DO NOTHING",
        params![
            row["machine_id"].as_str(),
            row["producer_id"].as_str(),
            row["sequence"].as_i64(),
            row.to_string()
        ],
    )?;
    Ok(())
}

fn put_producer(db: &Connection, row: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO core_usage_producers VALUES (?1,?2,?3)
        ON CONFLICT(machine_id,producer_id) DO UPDATE SET body=excluded.body",
        params![
            row["machine_id"].as_str(),
            row["producer_id"].as_str(),
            row.to_string()
        ],
    )?;
    Ok(())
}

fn require_machines(db: &Connection) -> Result<String> {
    ensure!(
        ledger_place::has::<MachineTables>(db)?,
        "move Machines to Home before usage"
    );
    let generation: String = db.query_row(
        "SELECT generation FROM core_machines_moved WHERE singleton=1",
        [],
        |row| row.get(0),
    )?;
    ensure!(!generation.is_empty(), "missing Machines generation");
    db.prepare("SELECT id, connection_epoch, revoked_at_ms FROM core_machines_rows")?;
    Ok(generation)
}

impl Domain for Usage {
    const FORMAT: u32 = ledger_format::USAGE;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &TABLES;
    const EXPIRES: bool = true;
    const COPY_IN_DOUBT: bool = true;
    const COMMAND: &'static str = "matrix operator home-domains";
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.usage
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("usage requires SQLite")
        };
        let pool = &db.pool;
        Ok(Rows {
            events: main_rows(
                pool,
                EVENTS,
                PROVIDER_USAGE_COLUMNS,
                "machine_id,producer_id,sequence",
            )
            .await?,
            producers: main_rows(pool, PRODUCERS, PRODUCER_COLUMNS, "machine_id,producer_id")
                .await?,
            execution: main_rows(pool, EXECUTION, "account,machine_id", "account").await?,
        })
    }

    fn read(db: &Connection) -> Result<Rows> {
        Ok(Rows {
            events: bodies(
                db,
                "SELECT body FROM core_usage_events ORDER BY machine_id,producer_id,sequence",
            )?,
            producers: bodies(
                db,
                "SELECT body FROM core_usage_producers ORDER BY machine_id,producer_id",
            )?,
            execution: bodies(
                db,
                "SELECT json_object('account',account,'machine_id',machine_id)
                FROM core_usage_execution ORDER BY account",
            )?,
        })
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, at_ms: i64) -> Result<()> {
        // A Machines settlement can clear and rewrite the same generation
        // in one transaction. Only its committed owner matters.
        let machines = require_machines(tx)?;
        tx.of::<MachineTables>().execute_batch(
            "CREATE TRIGGER IF NOT EXISTS core_machines_usage_generation
             BEFORE UPDATE OF generation ON core_machines_moved
             WHEN EXISTS(SELECT 1 FROM core_usage_moved WHERE machines<>NEW.generation)
             BEGIN SELECT RAISE(ABORT,'return usage before changing Machines generation'); END;",
        )?;
        for row in &rows.events {
            insert_usage_event_row(tx, row)?;
        }
        for row in &rows.producers {
            put_producer(tx, row)?;
        }
        for row in &rows.execution {
            tx.execute(
                "INSERT INTO core_usage_execution VALUES (?,?)",
                params![row["account"].as_str(), row["machine_id"].as_str()],
            )?;
        }
        tx.execute(
            "INSERT INTO core_usage_moved(singleton,at_ms,machines) VALUES(1,?,?)",
            params![at_ms, machines],
        )?;
        Ok(())
    }
}

impl Back for Usage {
    const RETURN_RECEIPT: Option<&'static str> = Some(moving::RETURNED);
    const TABLES: &'static [&'static str] = &[
        "core_usage_events",
        "core_usage_producers",
        "core_usage_execution",
        "core_usage_moved",
    ];
    fn for_main(db: &Connection) -> Result<Rows> {
        Self::read(db)
    }
    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        Ok(vec![
            Table {
                name: EVENTS,
                key: &["machine_id", "producer_id", "sequence"],
                kept: &[],
                rows: rows.events.clone(),
            },
            Table {
                name: PRODUCERS,
                key: &["machine_id", "producer_id"],
                kept: &[],
                rows: rows.producers.clone(),
            },
            Table {
                name: EXECUTION,
                key: &["account"],
                kept: &[],
                rows: rows.execution.clone(),
            },
        ])
    }
}
