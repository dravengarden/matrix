//! Background commands and standalone browsers as rows of the Home ledger, for
//! the actor `task:<id>`. Nothing in production uses this yet.
use anyhow::{Result, bail, ensure};
use rusqlite::params;
use serde_json::json;

use super::{
    StorageBackend, Store,
    background_commands::BackgroundCommandRecord as Record,
    ledger_place::{Back, Domain, Place, Table, with},
    notices::start::Said,
    observed_sql as sql,
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    ledger_format,
};

pub mod browsers;
pub mod commands;
mod moved;
pub mod steps;

pub struct TaskTables;

impl CoreTables for TaskTables {
    const NAME: &'static str = "tasks";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_tasks_commands(
            command TEXT PRIMARY KEY,
            session TEXT NOT NULL,
            owner TEXT NOT NULL,
            -- Empty for a session without a named account.
            account TEXT NOT NULL,
            machine TEXT NOT NULL,
            operation TEXT NOT NULL,
            active INTEGER NOT NULL,
            -- Active, or its cleanup is not confirmed.
            held INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            entry TEXT NOT NULL,
            UNIQUE(session, operation)
        ) STRICT;
        CREATE INDEX core_tasks_commands_session
            ON core_tasks_commands(session, created_at_ms);
        CREATE INDEX core_tasks_commands_held
            ON core_tasks_commands(machine) WHERE held;
        CREATE INDEX core_tasks_commands_owner
            ON core_tasks_commands(owner) WHERE active;
        CREATE TABLE core_tasks_browsers(
            browser TEXT PRIMARY KEY,
            owner TEXT NOT NULL,
            machine TEXT NOT NULL,
            created_ms INTEGER NOT NULL,
            -- A deletion or a Clear data request is not finished.
            pending INTEGER NOT NULL,
            entry TEXT NOT NULL
        ) STRICT;
        CREATE INDEX core_tasks_browsers_owner
            ON core_tasks_browsers(owner, created_ms, browser);
        -- What the owner's changes of browsers answered.
        CREATE TABLE core_tasks_receipts(
            owner TEXT NOT NULL,
            operation TEXT NOT NULL,
            request_hash TEXT NOT NULL,
            result TEXT NOT NULL,
            created_ms INTEGER NOT NULL,
            PRIMARY KEY(owner, operation)
        ) STRICT;
        -- Present once this ledger, and not the main Store, has the tasks.
        CREATE TABLE core_tasks_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            -- Of the move that brought them, as in the mark of the main Store.
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
    "];
}

/// The actors `task:<id>` in the open Home.
pub trait TaskCommands: Send + Sync {
    /// The command afterwards, and whether the step changed it. `None`: there is no
    /// such command. An error means that nobody knows whether the step was done.
    fn step<'a>(&'a self, command: &'a str, step: steps::Step) -> Said<'a, Option<(Record, bool)>>;
    fn browser<'a>(&'a self, browser: &'a str, command: steps::Command) -> Said<'a, steps::Answer>;
}

type Tx<'a> = CoreTx<'a, TaskTables>;

/// Every row, sorted.
#[derive(Clone, Debug, PartialEq)]
pub struct Rows {
    commands: Vec<commands::Entry>,
    browsers: Vec<(String, browsers::Browser)>,
    receipts: Vec<browsers::Receipt>,
}

impl Domain for TaskTables {
    const FORMAT: u32 = ledger_format::WORK;
    const REPEATS: bool = true;
    const TOGETHER: &'static [&'static str] = &crate::store::notices::moving::WORK;
    type Rows = Rows;

    fn main_tables() -> Vec<String> {
        FENCED.map(Into::into).into()
    }

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.tasks
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only the tasks of a SQLite Store move")
        };
        let mut commands = Vec::new();
        for (record, told) in db.all_background_commands().await? {
            ensure!(
                !(told && record.state.is_active()),
                "the command {} cannot move: its session has a notice, but it is not over",
                record.command_id
            );
            commands.push(commands::Entry {
                record,
                // Whether the last Controller sent the start is not known, so
                // nobody sends it again. The next question to the Machine tells.
                asked: true,
                starting: false,
                unheard: None,
                told,
            });
        }
        let owners: Vec<String> =
            sql::query_scalar("SELECT DISTINCT owner_user_id FROM standalone_browsers")
                .fetch_all(&db.pool)
                .await?;
        let mut browsers = Vec::new();
        for owner in owners {
            let all = store.browsers_in_main(&owner).await?;
            browsers.extend(all.into_iter().map(|browser| (owner.clone(), browser)));
        }
        browsers.sort_by(|a, b| a.1.browser_id.cmp(&b.1.browser_id));
        let receipts = sql::query_as(
            "SELECT owner_user_id AS owner, operation_id AS operation, request_hash, result, \
             created_ms FROM standalone_browser_operations ORDER BY 1,2",
        );
        Ok(Rows {
            commands,
            browsers,
            receipts: receipts.fetch_all(&db.pool).await?,
        })
    }

    fn read(db: &Connection) -> Result<Rows> {
        let mut query = db.prepare("SELECT entry FROM core_tasks_commands ORDER BY command")?;
        let commands = query.query_map([], |row| commands::entry(row, 0))?;
        Ok(Rows {
            commands: commands.collect::<Result<_, _>>()?,
            browsers: browsers::all(db)?,
            receipts: browsers::receipts(db)?,
        })
    }

    fn write(tx: &Tx<'_>, rows: &Rows, at_ms: i64) -> Result<()> {
        for entry in &rows.commands {
            commands::insert(tx, entry)?;
        }
        for (owner, browser) in &rows.browsers {
            browsers::insert(tx, owner, browser)?;
        }
        for receipt in &rows.receipts {
            browsers::keep(tx, receipt)?;
        }
        tx.execute(
            "INSERT INTO core_tasks_moved(singleton,at_ms) VALUES(1,?)",
            params![at_ms],
        )?;
        Ok(())
    }
}

impl Back for TaskTables {
    const TABLES: &'static [&'static str] = &[
        "core_tasks_commands",
        "core_tasks_browsers",
        "core_tasks_receipts",
        "core_tasks_moved",
    ];

    fn for_main(db: &Connection) -> Result<Rows> {
        let mut rows = Self::read(db)?;
        for entry in &mut rows.commands {
            let id = &entry.record.command_id;
            ensure!(
                !entry.record.state.is_active(),
                "the command {id} is not over"
            );
            ensure!(
                entry.told || entry.unheard.is_none(),
                "nobody has heard yet that the command {id} did not start"
            );
            // What the main Store says of each that is over.
            entry.asked = true;
            entry.starting = false;
            entry.unheard = None;
        }
        Ok(rows)
    }

    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        let commands = rows.commands.iter();
        let commands = commands.map(|entry| serde_json::to_value(&entry.record));
        let browsers = rows.browsers.iter();
        let browsers =
            browsers.map(|(owner, browser)| with(browser, &json!({"owner_user_id": owner})));
        let receipts = rows.receipts.iter().map(|receipt| {
            json!({
                "owner_user_id": receipt.owner,
                "operation_id": receipt.operation,
                "request_hash": receipt.request_hash,
                "result": receipt.result,
                "created_ms": receipt.created_ms,
            })
        });
        let table = |name, key, rows| Table {
            name,
            key,
            kept: &[],
            rows,
        };
        Ok(vec![
            table(
                "background_commands",
                &["command_id"],
                commands.collect::<Result<_, _>>()?,
            ),
            table(
                "standalone_browsers",
                &["owner_user_id", "browser_id"],
                browsers.collect::<Result<_>>()?,
            ),
            table(
                "standalone_browser_operations",
                &["owner_user_id", "operation_id"],
                receipts.collect(),
            ),
        ])
    }
}

/// From the mark on, these rows of the main Store do not change any more. They
/// can still be deleted with their session.
pub(super) const FENCED: [&str; 3] = [
    "background_commands",
    "standalone_browsers",
    "standalone_browser_operations",
];

#[cfg(test)]
mod tests;
