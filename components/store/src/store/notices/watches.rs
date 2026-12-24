//! The watches that the actor `notices:<session>` keeps: "tell me when the turn
//! of my message to another session ends". The sender is the session that waits.
//!
//! No row moves. A watch ends after a day at most, so those of the main Store
//! end there. From the mark on, it takes no new ones.
use std::path::Path;

use anyhow::{Context as _, Result, anyhow, ensure};
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{Domain, Place},
    },
};

/// In the whole Home, as long as a result was not handed over yet.
pub const MOST: usize = 256;

pub struct WatchTables;

impl CoreTables for WatchTables {
    const NAME: &'static str = "watches";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_watches_rows(
            sender TEXT NOT NULL,
            target TEXT NOT NULL,
            -- The message ID of the prompt in the target.
            prompt TEXT NOT NULL,
            owner TEXT,
            kind TEXT NOT NULL,
            started_at_ms INTEGER NOT NULL,
            -- When the sessions were created, so that no other takes their ID.
            sender_born_ms INTEGER,
            target_born_ms INTEGER,
            -- The lease of both sessions. It stays the same when the watch moves
            -- to another sender.
            work TEXT NOT NULL,
            -- Its result was offered to the call that still waits.
            offered INTEGER NOT NULL,
            result TEXT,
            settled_at_ms INTEGER,
            reminders TEXT NOT NULL,
            PRIMARY KEY(sender, target, prompt),
            CHECK((result IS NULL)=(settled_at_ms IS NULL))
        ) STRICT;
        CREATE TABLE core_watches_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

type Tx<'a> = CoreTx<'a, WatchTables>;

/// What was said about a target that shows no activity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminders {
    /// Also numbers their message IDs.
    pub sent: usize,
    /// One for each watch.
    pub idle: bool,
    /// Notices that are wrong once the target shows activity.
    pub standing: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub target: String,
    pub prompt: String,
    pub owner: Option<String>,
    pub kind: String,
    pub started_at_ms: i64,
    pub sender_born_ms: Option<i64>,
    pub target_born_ms: Option<i64>,
    pub work: String,
    pub offered: bool,
    /// The text for the sender, and since when it waits for others.
    pub result: Option<(String, i64)>,
    pub reminders: Reminders,
}

impl Watch {
    /// Its sender still waits for the turn to end.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.result.is_none() && !self.offered
    }
}

fn watch(row: &Row<'_>) -> rusqlite::Result<Watch> {
    let reminders: String = row.get(11)?;
    Ok(Watch {
        target: row.get(0)?,
        prompt: row.get(1)?,
        owner: row.get(2)?,
        kind: row.get(3)?,
        started_at_ms: row.get(4)?,
        sender_born_ms: row.get(5)?,
        target_born_ms: row.get(6)?,
        work: row.get(7)?,
        offered: row.get(8)?,
        result: row.get::<_, Option<String>>(9)?.zip(row.get(10)?),
        reminders: serde_json::from_str(&reminders).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(11, rusqlite::types::Type::Text, error.into())
        })?,
    })
}

/// The watches of a sender, by target and prompt.
///
/// # Errors
/// When the ledger cannot be read.
pub fn of(db: &Connection, sender: &str) -> Result<Vec<Watch>> {
    let mut query = db.prepare(
        "SELECT target,prompt,owner,kind,started_at_ms,sender_born_ms,target_born_ms,work,
             offered,result,settled_at_ms,reminders
         FROM core_watches_rows WHERE sender=? ORDER BY target,prompt",
    )?;
    let all = query.query_map([sender], watch)?;
    Ok(all.collect::<Result<_, _>>()?)
}

/// How many there are, of all senders.
///
/// # Errors
/// When the ledger cannot be read.
pub fn count(db: &Connection) -> Result<usize> {
    let count: i64 = db.query_row("SELECT count(*) FROM core_watches_rows", [], |r| r.get(0))?;
    Ok(usize::try_from(count)?)
}

/// Add a watch, or replace it.
///
/// # Errors
/// When it cannot be stored.
pub fn put(tx: &Tx<'_>, sender: &str, watch: &Watch) -> Result<()> {
    let (result, settled_at_ms) = watch.result.clone().unzip();
    tx.execute(
        "INSERT OR REPLACE INTO core_watches_rows VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            sender,
            watch.target,
            watch.prompt,
            watch.owner,
            watch.kind,
            watch.started_at_ms,
            watch.sender_born_ms,
            watch.target_born_ms,
            watch.work,
            watch.offered,
            result,
            settled_at_ms,
            serde_json::to_string(&watch.reminders)?
        ],
    )?;
    Ok(())
}

/// Refuse the commit that would begin one too many. Only for a new watch: one
/// that moves between sessions is in no table for a while, and must arrive.
///
/// # Errors
/// When there are more than [`MOST`].
pub fn within_limit(tx: &Tx<'_>) -> Result<()> {
    ensure!(count(tx)? <= MOST, "too many watches");
    Ok(())
}

/// # Errors
/// When it cannot be deleted.
pub fn remove(tx: &Tx<'_>, sender: &str, target: &str, prompt: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM core_watches_rows WHERE sender=? AND target=? AND prompt=?",
        [sender, target, prompt],
    )?;
    Ok(())
}

impl Domain for WatchTables {
    const FORMAT: u32 = ledger_format::WATCHES;
    type Rows = ();

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.watches
    }

    fn read_main(store: &Store) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(match &store.backend {
            StorageBackend::Sqlite(_) => Ok(()),
            StorageBackend::Postgres(_) => Err(anyhow!("only the watches of a SQLite Store move")),
        })
    }

    fn read(_: &Connection) -> Result<()> {
        Ok(())
    }

    fn write(tx: &Tx<'_>, (): &(), at_ms: i64) -> Result<()> {
        tx.execute("INSERT INTO core_watches_moved VALUES(1,?)", [at_ms])?;
        Ok(())
    }
}

impl Store {
    /// From here on, new watches are kept in the ledger of the open Home. Those
    /// of the main Store can still change and end.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow it.
    /// A failure leaves new watches in the main Store.
    pub async fn move_watches(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_watches_as(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_watches`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_watches_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_watches_as(home, ledger, floor, &[ledger_format::WATCHES])
            .await
    }

    async fn move_watches_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&ledger_format::WATCHES)
                && ledger_format::reader_floor(floor) >= ledger_format::WATCHES,
            "rollback_release_unverified"
        );
        if self.stay::<WatchTables>().await?.home().is_some() {
            return Ok(());
        }
        self.fence_moved::<WatchTables>(&["peer_watches"], &["INSERT"])
            .await?;
        self.move_domain::<WatchTables>(home, ledger, floor, writes)
            .await
            .context("new watches stay in the main Store")
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
