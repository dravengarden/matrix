//! The rows of the actor `notices:<session>`, and their import from the main
//! Store.
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, Row, params};
use serde_json::Value;

use super::rules::Notice;
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    agent_model::NoticeKind,
    ledger_format,
    store::{
        NoticeDeliveryState as State, StorageBackend, Store,
        ledger_place::{Domain, Place},
        managed_calls::{kind_key, kind_table},
        observed_sql as sql,
    },
};

pub struct NoticeTables;

impl CoreTables for NoticeTables {
    const NAME: &'static str = "notices";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_notices_rows(
            notice TEXT PRIMARY KEY,
            -- The session that is told.
            session TEXT NOT NULL,
            -- The call, command, workflow or watch it is about.
            subject TEXT NOT NULL,
            -- The message ID of its prompt and echo. Only an imported row has
            -- another one than `notice`.
            delivery TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('enqueued','accepted','consumed','unknown')),
            echo_seq INTEGER,
            reason TEXT,
            -- The command for the session, until the session has answered it.
            tell TEXT,
            -- How the row ends if the session takes the notice back.
            withdraw TEXT,
            -- The turn that could have used it is over.
            turn_over INTEGER NOT NULL DEFAULT 0,
            -- Of the last report that the session gave. An older one is late.
            revision INTEGER NOT NULL DEFAULT 0,
            -- The other columns of an imported row, as JSON.
            old TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            UNIQUE(session, delivery)
        ) STRICT;
        CREATE INDEX core_notices_open ON core_notices_rows(session)
            WHERE state<>'consumed';
        -- Present once this ledger, and not the main Store, has the notices.
        CREATE TABLE core_notices_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            notices INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

type Tx<'a> = CoreTx<'a, NoticeTables>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub subject: String,
    pub notice: Notice,
    /// JSON. The session has not answered it yet.
    pub tell: Option<String>,
    /// JSON: the state and reason that the withdrawal asked for.
    pub withdraw: Option<String>,
    pub turn_over: bool,
    pub revision: u64,
}

const COLUMNS: &str =
    "notice,subject,delivery,state,echo_seq,reason,tell,withdraw,turn_over,revision";

fn state(code: &str) -> rusqlite::Result<State> {
    State::parse(code).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, error.into())
    })
}

fn entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        subject: row.get(1)?,
        notice: Notice {
            delivery: row.get(2)?,
            state: state(&row.get::<_, String>(3)?)?,
            echo_seq: row.get(4)?,
            reason: row.get(5)?,
        },
        tell: row.get(6)?,
        withdraw: row.get(7)?,
        turn_over: row.get(8)?,
        revision: row.get(9)?,
    })
}

/// # Errors
/// When the ledger cannot be read, or the notice belongs to another session.
pub fn one(db: &Connection, session: &str, notice: &str) -> Result<Option<Entry>> {
    let found = db
        .query_row(
            &format!("SELECT {COLUMNS},session FROM core_notices_rows WHERE notice=?"),
            [notice],
            |row| Ok((entry(row)?, row.get::<_, String>(10)?)),
        )
        .optional()?;
    found
        .map(|(entry, owner)| {
            ensure!(owner == session, "a notice of another session");
            Ok(entry)
        })
        .transpose()
}

/// The notices of a session that a row of its transcript can still change.
///
/// # Errors
/// When the ledger cannot be read.
pub fn following(db: &Connection, session: &str) -> Result<Vec<Entry>> {
    let mut query = db.prepare(&format!(
        "SELECT {COLUMNS} FROM core_notices_rows
         WHERE session=? AND state<>'consumed' ORDER BY created_at_ms,notice"
    ))?;
    let all = query.query_map([session], entry)?;
    let mut all: Vec<Entry> = all.collect::<Result<_, _>>()?;
    all.retain(|entry| entry.notice.follows());
    Ok(all)
}

fn seq(value: Option<u64>) -> Result<Option<i64>> {
    Ok(value.map(i64::try_from).transpose()?)
}

/// # Errors
/// When there is such a row already.
pub fn insert(tx: &Tx<'_>, session: &str, entry: &Entry, at_ms: i64) -> Result<()> {
    let Notice {
        delivery,
        state,
        echo_seq,
        reason,
    } = &entry.notice;
    tx.execute(
        "INSERT INTO core_notices_rows VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?12,NULL,?11,?11)",
        params![
            entry.id,
            session,
            entry.subject,
            delivery,
            state.code(),
            seq(*echo_seq)?,
            reason,
            entry.tell,
            entry.withdraw,
            entry.turn_over,
            at_ms,
            seq(Some(entry.revision))?
        ],
    )?;
    Ok(())
}

/// # Errors
/// When the session has no such notice.
pub fn update(tx: &Tx<'_>, session: &str, entry: &Entry, at_ms: i64) -> Result<()> {
    let changed = tx.execute(
        "UPDATE core_notices_rows SET state=?3, echo_seq=?4, reason=?5, tell=?6, withdraw=?7,
             turn_over=?8, revision=?10, updated_at_ms=max(updated_at_ms+1,?9)
         WHERE notice=?1 AND session=?2",
        params![
            entry.id,
            session,
            entry.notice.state.code(),
            seq(entry.notice.echo_seq)?,
            entry.notice.reason,
            entry.tell,
            entry.withdraw,
            entry.turn_over,
            at_ms,
            seq(Some(entry.revision))?
        ],
    )?;
    ensure!(changed == 1, "unknown notice");
    Ok(())
}

/// The session was purged, and its notices go with it.
///
/// # Errors
/// When the rows cannot be deleted.
pub fn forget(tx: &Tx<'_>, session: &str) -> Result<()> {
    tx.execute("DELETE FROM core_notices_rows WHERE session=?", [session])?;
    Ok(())
}

/// The kinds that move with this format, and the column with their subject.
/// Those of subagents and swarms move with their owners.
const MOVES: [(NoticeKind, &str); 5] = [
    (NoticeKind::Call, "call_id"),
    (NoticeKind::BackgroundCommand, "command_id"),
    (NoticeKind::Workflow, "workflow_id"),
    (NoticeKind::Peer, "completion_id"),
    (NoticeKind::Approval, "approval_id"),
];

/// Columns that a row of the ledger has too.
const COMMON: [&str; 7] = [
    "completion_id",
    "parent_session_id",
    "state",
    "echo_seq",
    "reason",
    "created_at_ms",
    "updated_at_ms",
];

/// A row as the main Store had it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, sqlx::FromRow)]
pub struct Imported {
    notice: String,
    session: String,
    subject: String,
    delivery: String,
    state: String,
    echo_seq: Option<i64>,
    reason: Option<String>,
    old: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Imported {
    /// Another key order is the same row.
    fn normal(mut self) -> Result<Self> {
        self.old = serde_json::from_str::<Value>(&self.old)?.to_string();
        Ok(self)
    }
}

impl Domain for NoticeTables {
    const FORMAT: u32 = ledger_format::NOTICES;
    type Rows = Vec<Imported>;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.notices
    }

    async fn read_main(store: &Store) -> Result<Vec<Imported>> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only the notices of a SQLite Store move")
        };
        let mut rows = Vec::new();
        for (kind, subject) in MOVES {
            let table = kind_table(kind);
            let columns: Vec<String> = sql::query_scalar("SELECT name FROM pragma_table_info($1)")
                .bind(table)
                .fetch_all(&db.pool)
                .await?;
            let others = columns
                .iter()
                .filter(|name| !COMMON.contains(&name.as_str()))
                .map(|name| format!("'{name}',{name}"))
                .collect::<Vec<_>>()
                .join(",");
            let all = format!(
                "SELECT completion_id AS notice, parent_session_id AS session, \
                 {subject} AS subject, {} AS delivery, state, echo_seq, reason, \
                 json_object({others}) AS old, created_at_ms, updated_at_ms FROM {table}",
                kind_key(kind, None)
            );
            let found: Vec<Imported> = sql::query_as(&all).fetch_all(&db.pool).await?;
            rows.extend(found);
        }
        let open = rows
            .iter()
            .filter(|row| !matches!(row.state.as_str(), "consumed" | "unknown"));
        let open = open.count();
        ensure!(open == 0, "{open} notices are not settled yet");
        let mut rows = rows
            .into_iter()
            .map(Imported::normal)
            .collect::<Result<Vec<_>>>()?;
        rows.sort_unstable();
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Vec<Imported>> {
        let mut query = db.prepare(
            "SELECT notice,session,subject,delivery,state,echo_seq,reason,old,
                 created_at_ms,updated_at_ms FROM core_notices_rows",
        )?;
        let rows = query.query_map([], |row| {
            Ok(Imported {
                notice: row.get(0)?,
                session: row.get(1)?,
                subject: row.get(2)?,
                delivery: row.get(3)?,
                state: row.get(4)?,
                echo_seq: row.get(5)?,
                reason: row.get(6)?,
                old: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                created_at_ms: row.get(8)?,
                updated_at_ms: row.get(9)?,
            })
        })?;
        let mut rows = rows.collect::<Result<Vec<_>, _>>()?;
        rows.sort_unstable();
        Ok(rows)
    }

    fn write(tx: &Tx<'_>, rows: &Vec<Imported>, at_ms: i64) -> Result<()> {
        for row in rows {
            tx.prepare_cached(
                "INSERT INTO core_notices_rows VALUES(?,?,?,?,?,?,?,NULL,NULL,0,0,?,?,?)",
            )?
            .execute(params![
                row.notice,
                row.session,
                row.subject,
                row.delivery,
                row.state,
                row.echo_seq,
                row.reason,
                row.old,
                row.created_at_ms,
                row.updated_at_ms
            ])?;
        }
        tx.execute(
            "INSERT INTO core_notices_moved VALUES(1,?,?)",
            params![rows.len(), at_ms],
        )?;
        Ok(())
    }
}

impl Store {
    /// Move the settled notices into the ledger of the open Home. Refused while
    /// one is open: a notice that began in the main Store ends there. From the
    /// mark on, the main Store refuses every change of the old rows.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow it.
    /// A failure leaves them in the main Store.
    pub async fn move_notices(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_notices_as(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_notices`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_notices_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_notices_as(home, ledger, floor, &[ledger_format::NOTICES])
            .await
    }

    async fn move_notices_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&ledger_format::NOTICES)
                && ledger_format::reader_floor(floor) >= ledger_format::NOTICES,
            "rollback_release_unverified"
        );
        if self.stay::<NoticeTables>().await?.home().is_some() {
            return Ok(());
        }
        // Before the mark, so that an open notice is not even held up.
        NoticeTables::read_main(self).await?;
        let tables = MOVES.map(|(kind, _)| kind_table(kind));
        self.fence_moved::<NoticeTables>(&tables, &["INSERT", "UPDATE"])
            .await?;
        self.move_domain::<NoticeTables>(home, ledger, floor, writes)
            .await
            .context("the notices stay in the main Store")
    }
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;
