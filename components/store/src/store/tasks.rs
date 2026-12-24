//! Background commands and standalone browsers as rows of the Home ledger, for
//! the actor `task:<id>`. Nothing in production uses this yet.
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::params;

use super::{
    StorageBackend, Store,
    ledger_place::{Domain, Place},
    observed_sql as sql,
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format,
};

pub mod browsers;
pub mod commands;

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
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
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
    const FORMAT: u32 = ledger_format::TASKS;
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.tasks
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only the tasks of a SQLite Store move")
        };
        let mut commands = Vec::new();
        for (record, told) in db.all_background_commands().await? {
            commands.push(commands::Entry {
                record,
                asked: true,
                starting: false,
                unheard: None,
                told,
            });
        }
        let open = commands.iter().filter(|entry| entry.record.is_held());
        let open = open.count();
        ensure!(open == 0, "{open} background commands are not over yet");
        let owners: Vec<String> =
            sql::query_scalar("SELECT DISTINCT owner_user_id FROM standalone_browsers")
                .fetch_all(&db.pool)
                .await?;
        let mut browsers = Vec::new();
        for owner in owners {
            let all = store.standalone_browsers(&owner).await?;
            browsers.extend(all.into_iter().map(|browser| (owner.clone(), browser)));
        }
        let open = browsers.iter().filter(|(_, browser)| browser.pending());
        let open = open.count();
        ensure!(open == 0, "{open} browsers have unfinished work");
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
        tx.execute("INSERT INTO core_tasks_moved VALUES(1,?)", params![at_ms])?;
        Ok(())
    }
}

/// From the mark on, these rows of the main Store do not change any more. They
/// can still be deleted with their session.
const FENCED: [&str; 3] = [
    "background_commands",
    "standalone_browsers",
    "standalone_browser_operations",
];

impl Store {
    /// Move the commands and browsers into the ledger of the open Home. Refused
    /// while a command is not over or a browser has unfinished work: that ends
    /// in the main Store.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow it.
    /// A failure leaves them in the main Store.
    pub async fn move_tasks(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_tasks_as(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_tasks`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_tasks_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_tasks_as(home, ledger, floor, &[ledger_format::TASKS])
            .await
    }

    async fn move_tasks_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&ledger_format::TASKS)
                && ledger_format::reader_floor(floor) >= ledger_format::TASKS,
            "rollback_release_unverified"
        );
        if self.stay::<TaskTables>().await?.home().is_some() {
            return Ok(());
        }
        // Before the mark, so that open work is not even held up.
        TaskTables::read_main(self).await?;
        self.fence_moved::<TaskTables>(&FENCED, &["INSERT", "UPDATE"])
            .await?;
        self.move_domain::<TaskTables>(home, ledger, floor, writes)
            .await
            .context("the tasks stay in the main Store")
    }
}

#[cfg(test)]
mod tests;
