//! What a user has seen of a session's tasks: in the main Store, or in the
//! Home ledger, where the user's actor writes it.
//!
//! The ledger decides which. The main Store keeps a note, so that a start
//! without the ledger refuses to answer from the rows a move left behind: they
//! would report tasks as unseen, and push them again.
use std::{
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, RwLock},
};

use anyhow::{Result, bail, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    ledger_format,
    store::{StorageBackend, Store, observed_sql as sql},
};

/// The note in the main Store, see `ledger.rs`.
const IN_USE: &str = "acknowledgement_ledger:in_use";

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
            seen INTEGER NOT NULL,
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

#[derive(Clone)]
pub(super) struct Home {
    ledger: Ledger,
    commands: Arc<dyn AcknowledgementCommands>,
}

#[derive(Clone, Default)]
enum Source {
    #[default]
    Main,
    Home(Home),
    /// They left the main Store, and their ledger is not here.
    Lost,
}

/// Set at a start, before the first request.
#[derive(Default)]
pub(in crate::store) struct Place(RwLock<Source>);

impl Place {
    fn set(&self, source: Source) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = source;
    }

    /// The ledger that has them, `None` for the main Store.
    pub(super) fn home(&self) -> Result<Option<Home>> {
        let source = self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match source {
            Source::Main => Ok(None),
            Source::Home(home) => Ok(Some(home)),
            Source::Lost => bail!("the acknowledgements are in the Home, which is not here"),
        }
    }
}

impl Home {
    async fn read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let ledger = self.ledger.clone();
        spawn_blocking(move || ledger.read(read)).await?
    }

    pub(super) async fn acknowledge(
        &self,
        owner: &str,
        session: &str,
        task_key: &str,
        marker: &str,
        at_ms: i64,
    ) -> Result<()> {
        let command = Command::Acknowledge {
            session: session.into(),
            task_key: task_key.into(),
            marker: marker.into(),
            at_ms,
        };
        self.commands.acknowledge(owner, command).await
    }

    pub(super) async fn acknowledged(&self, key: [&str; 4]) -> Result<bool> {
        let key = key.map(str::to_owned);
        self.read(move |db| {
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
        &self,
        owner: &str,
        session: &str,
    ) -> Result<Vec<(String, String)>> {
        let key = [owner.to_owned(), session.to_owned()];
        self.read(move |db| {
            let mut query = db.prepare_cached(
                "SELECT task_key,marker FROM core_acknowledgements_seen
                 WHERE owner=? AND session=?",
            )?;
            let rows = query.query_map(key, |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
    }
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

fn moved(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_acknowledgements_moved)",
        [],
        |row| row.get(0),
    )?)
}

type Row = (String, String, String, String, i64);

fn all(db: &Connection) -> Result<Vec<Row>> {
    let mut query =
        db.prepare("SELECT owner,session,task_key,marker,at_ms FROM core_acknowledgements_seen")?;
    let rows = query.query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

impl Store {
    /// Find out where the acknowledgements are, and move them if this release
    /// and this host allow it. Call it once at a start, also without a Home.
    /// If the ledger cannot tell, they are unavailable, never outdated.
    ///
    /// # Errors
    /// When either place cannot be read, or the move fails. A failed move
    /// leaves them where they were.
    pub async fn connect_acknowledgements(
        &self,
        home: Option<(&Ledger, Arc<dyn AcknowledgementCommands>)>,
    ) -> Result<()> {
        let floor = self.portolan.preferences.floor().filter(|floor| {
            ledger_format::WRITES.contains(&ledger_format::ACKNOWLEDGEMENTS)
                && ledger_format::reader_floor(floor) >= ledger_format::ACKNOWLEDGEMENTS
        });
        self.connect_acknowledgements_as(home, floor, ledger_format::WRITES)
            .await
    }

    /// The start of a later release, which puts the format in use.
    ///
    /// # Errors
    /// Like a start of this one.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn connect_acknowledgements_for_test(
        &self,
        home: (&Ledger, Arc<dyn AcknowledgementCommands>),
        floor: &Path,
    ) -> Result<()> {
        let writes = &[ledger_format::ACKNOWLEDGEMENTS];
        self.connect_acknowledgements_as(Some(home), Some(floor), writes)
            .await
    }

    async fn connect_acknowledgements_as(
        &self,
        home: Option<(&Ledger, Arc<dyn AcknowledgementCommands>)>,
        floor: Option<&Path>,
        writes: &'static [u32],
    ) -> Result<()> {
        // Closed until both places have answered.
        self.acknowledgements.set(Source::Lost);
        let Some((ledger, commands)) = home else {
            if !self.ledger_may_have(IN_USE).await? {
                self.acknowledgements.set(Source::Main);
            }
            return Ok(());
        };
        let tables = ledger.clone();
        spawn_blocking(move || tables.install_core::<AcknowledgementTables>()).await??;
        let read = async || {
            let ledger = ledger.clone();
            spawn_blocking(move || ledger.read(moved)).await?
        };
        let mut result = Ok(());
        if !read().await?
            && let Some(floor) = floor
        {
            result = self.move_acknowledgements(ledger, floor, writes).await;
        }
        let moved = read().await?;
        self.note_ledger_has(IN_USE, moved).await?;
        if moved {
            let ledger = ledger.clone();
            self.acknowledgements
                .set(Source::Home(Home { ledger, commands }));
            self.forget_acknowledgements_of_purged_sessions().await?;
        } else {
            self.acknowledgements.set(Source::Main);
        }
        result
    }

    async fn move_acknowledgements(
        &self,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        const ALL: &str = "SELECT owner_user_id,session_id,task_key,marker,acknowledged_at_ms \
             FROM task_acknowledgements";
        let mut rows: Vec<Row> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(ALL).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(ALL).fetch_all(&db.pool).await?,
        };
        self.note_ledger_has(IN_USE, true).await?;
        let (floor, now) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        ledger
            .core::<AcknowledgementTables, _>(WriteClass::Control, move |tx| {
                for row in &rows {
                    tx.execute(
                        "INSERT INTO core_acknowledgements_seen VALUES(?,?,?,?,?)",
                        params![row.0, row.1, row.2, row.3, row.4],
                    )?;
                }
                let mut stored = all(tx)?;
                rows.sort_unstable();
                stored.sort_unstable();
                ensure!(rows == stored, "the ledger has other acknowledgements");
                tx.execute(
                    "INSERT INTO core_acknowledgements_moved VALUES(1,?,?)",
                    params![i64::try_from(rows.len())?, now],
                )?;
                ledger_format::mark_as(tx, &floor, ledger_format::ACKNOWLEDGEMENTS, writes)
            })
            .await
    }

    /// What a foreign key does in the main Store. Each purge of deleted
    /// sessions calls it, and each start.
    ///
    /// # Errors
    /// When either place cannot be read, or the ledger cannot be written.
    pub async fn forget_acknowledgements_of_purged_sessions(&self) -> Result<()> {
        const EXISTS: &str = "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)";
        let Some(home) = self.acknowledgements.home()? else {
            return Ok(());
        };
        let sessions: Vec<String> = home
            .read(|db| {
                let mut query =
                    db.prepare("SELECT DISTINCT session FROM core_acknowledgements_seen")?;
                let rows = query.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await?;
        let mut gone = Vec::new();
        for session in sessions {
            let exists: bool = match &self.backend {
                StorageBackend::Postgres(db) => {
                    let query = sql::query_scalar(EXISTS).bind(&session);
                    query.fetch_one(&db.pool).await?
                }
                StorageBackend::Sqlite(db) => {
                    let query = sql::query_scalar(EXISTS).bind(&session);
                    query.fetch_one(&db.pool).await?
                }
            };
            if !exists {
                gone.push(session);
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        home.ledger
            .core::<AcknowledgementTables, _>(WriteClass::Control, move |tx| {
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
