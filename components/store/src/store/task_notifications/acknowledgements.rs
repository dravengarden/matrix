//! What a user has seen of a session's tasks: in the main Store, or in the
//! Home ledger, where the user's actor writes it.
//!
//! Without the ledger a moved Store refuses to answer: the rows a move left
//! behind would report tasks as unseen, and push them again.
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, PoisonError, RwLock},
};

use anyhow::{Context as _, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{Domain, Home, Place, main},
        observed_sql as sql,
    },
};

pub struct AcknowledgementTables;

impl CoreTables for AcknowledgementTables {
    const NAME: &'static str = "acknowledgements";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_acknowledgements_seen(
            owner TEXT NOT NULL,
            session TEXT NOT NULL,
            task_key TEXT NOT NULL,
            marker TEXT NOT NULL,
            at_ms INTEGER NOT NULL,
            PRIMARY KEY(owner, session, task_key, marker)
        ) STRICT;
        CREATE INDEX core_acknowledgements_session ON core_acknowledgements_seen(session);
        -- Present once this ledger, and not the main Store, has them.
        CREATE TABLE core_acknowledgements_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            entries INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

/// A command for one user's actor. Repeating it changes nothing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Acknowledge {
        session: String,
        task_key: String,
        marker: String,
        at_ms: i64,
    },
}

/// The users' actors in the open Home.
pub trait AcknowledgementCommands: Send + Sync {
    fn acknowledge(
        &self,
        owner: &str,
        command: Command,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send>>;
}

#[derive(Default)]
pub(in crate::store) struct Acknowledgements {
    pub(super) place: Place<AcknowledgementTables>,
    /// Set at each opening of a Home.
    commands: RwLock<Option<Arc<dyn AcknowledgementCommands>>>,
}

impl Acknowledgements {
    /// The user's actor stores it.
    pub(super) async fn command(&self, owner: &str, command: Command) -> Result<()> {
        let commands = self.commands.read();
        let commands = commands.unwrap_or_else(PoisonError::into_inner).clone();
        let commands = commands.context("the Home is not open")?;
        commands.acknowledge(owner, command).await
    }
}

pub(super) async fn acknowledged(home: &Arc<Home>, key: [&str; 4]) -> Result<bool> {
    let key = key.map(str::to_owned);
    home.read::<AcknowledgementTables, _>(move |db| {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_acknowledgements_seen
             WHERE owner=? AND session=? AND task_key=? AND marker=?)",
            key,
            |row| row.get(0),
        )?)
    })
    .await
}

pub(super) async fn of_session(
    home: &Arc<Home>,
    owner: &str,
    session: &str,
) -> Result<Vec<(String, String)>> {
    let key = [owner.to_owned(), session.to_owned()];
    home.read::<AcknowledgementTables, _>(move |db| {
        let mut query = db.prepare_cached(
            "SELECT task_key,marker FROM core_acknowledgements_seen
             WHERE owner=? AND session=?",
        )?;
        let rows = query.query_map(key, |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
    .await
}

/// Store a command of `owner`.
///
/// # Errors
/// When the row cannot be written.
pub fn store(tx: &CoreTx<'_, AcknowledgementTables>, owner: &str, command: &Command) -> Result<()> {
    let Command::Acknowledge {
        session,
        task_key,
        marker,
        at_ms,
    } = command;
    tx.execute(
        "INSERT OR IGNORE INTO core_acknowledgements_seen VALUES(?,?,?,?,?)",
        params![owner, session, task_key, marker, at_ms],
    )?;
    Ok(())
}

type Row = (String, String, String, String, i64);

impl Domain for AcknowledgementTables {
    const FORMAT: u32 = ledger_format::ACKNOWLEDGEMENTS;
    type Rows = Vec<Row>;

    fn place(store: &Store) -> &Place<Self> {
        &store.acknowledgements.place
    }

    async fn read_main(store: &Store) -> Result<Vec<Row>> {
        const ALL: &str = "SELECT owner_user_id,session_id,task_key,marker,acknowledged_at_ms \
             FROM task_acknowledgements";
        let mut rows: Vec<Row> = main!(store, db, sql::query_as(ALL).fetch_all(&db.pool).await?);
        rows.sort_unstable();
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Vec<Row>> {
        let mut query = db.prepare(
            "SELECT owner,session,task_key,marker,at_ms FROM core_acknowledgements_seen",
        )?;
        let rows = query.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?;
        let mut rows = rows.collect::<Result<Vec<Row>, _>>()?;
        rows.sort_unstable();
        Ok(rows)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Vec<Row>, at_ms: i64) -> Result<()> {
        for row in rows {
            tx.prepare_cached("INSERT INTO core_acknowledgements_seen VALUES(?,?,?,?,?)")?
                .execute(params![row.0, row.1, row.2, row.3, row.4])?;
        }
        tx.execute(
            "INSERT INTO core_acknowledgements_moved VALUES(1,?,?)",
            params![rows.len(), at_ms],
        )?;
        Ok(())
    }
}

impl Store {
    /// Find out where the acknowledgements are, before anything reads them.
    /// `home` is the state directory of the configured Home.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_acknowledgements(&self, home: Option<PathBuf>) -> Result<()> {
        self.locate_domain::<AcknowledgementTables>(home).await
    }

    /// Give them the open Home, whose actors write them once they have moved.
    ///
    /// # Errors
    /// When they are lost, or either place cannot be read.
    pub async fn connect_acknowledgements(
        &self,
        ledger: &Ledger,
        commands: Arc<dyn AcknowledgementCommands>,
    ) -> Result<()> {
        *self
            .acknowledgements
            .commands
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(commands);
        self.connect_domain::<AcknowledgementTables>(ledger).await?;
        self.forget_acknowledgements_of_purged_sessions().await
    }

    /// Move them into the ledger, after `connect_acknowledgements`. There is no
    /// way back.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow
    /// it. A failure leaves them in the main Store.
    pub async fn move_acknowledgements(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_domain::<AcknowledgementTables>(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_acknowledgements`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_acknowledgements_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        let writes = &[ledger_format::ACKNOWLEDGEMENTS];
        self.move_domain::<AcknowledgementTables>(home, ledger, floor, writes)
            .await
    }

    /// What a foreign key does in the main Store. Each purge of deleted
    /// sessions calls it, and each start.
    ///
    /// # Errors
    /// When either place cannot be read, or the ledger cannot be written.
    pub async fn forget_acknowledgements_of_purged_sessions(&self) -> Result<()> {
        const EXISTS: &str = "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)";
        let place = self.stay::<AcknowledgementTables>().await?;
        let Some(home) = place.home() else {
            return Ok(());
        };
        let sessions: Vec<String> = home
            .read::<AcknowledgementTables, _>(|db| {
                let mut query =
                    db.prepare("SELECT DISTINCT session FROM core_acknowledgements_seen")?;
                let rows = query.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await?;
        let mut gone = Vec::new();
        for session in sessions {
            let exists: bool = main!(
                self,
                db,
                sql::query_scalar(EXISTS)
                    .bind(&session)
                    .fetch_one(&db.pool)
                    .await?
            );
            if !exists {
                gone.push(session);
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        home.write::<AcknowledgementTables, _>(move |tx| {
            for session in &gone {
                tx.execute(
                    "DELETE FROM core_acknowledgements_seen WHERE session=?",
                    [session],
                )?;
            }
            Ok(())
        })
        .await
    }
}
