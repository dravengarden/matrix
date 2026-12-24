//! The rows of the actor `notices:<session>`, and their import from the main
//! Store.
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, Row, params};
use serde_json::Value;

use super::{rules::Notice, start::NoticeHold};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    agent_model::NoticeKind,
    ledger_format,
    store::{
        NoticeDeliveryState as State, NoticeDispatchProvenance, StorageBackend, Store,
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
            -- How the last Controller left an open row that was imported, until
            -- the recovery has decided about it.
            left_as TEXT CHECK(left_as IN ('unsent','handed_out','arrived')),
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            UNIQUE(session, delivery)
        ) STRICT;
        CREATE INDEX core_notices_open ON core_notices_rows(session)
            WHERE state<>'consumed';
        CREATE INDEX core_notices_left ON core_notices_rows(created_at_ms, notice)
            WHERE left_as IS NOT NULL;
        -- Present once this ledger, and not the main Store, has the notices.
        CREATE TABLE core_notices_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            notices INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

type Tx<'a> = CoreTx<'a, NoticeTables>;

/// How far an open notice was when the last Controller ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// No worker has ever got it.
    Unsent,
    /// A worker may have it. It is never sent again.
    HandedOut,
    /// Its echo is in the transcript, and the end of its turn was not seen.
    Arrived,
}

impl Left {
    const fn code(self) -> &'static str {
        match self {
            Self::Unsent => "unsent",
            Self::HandedOut => "handed_out",
            Self::Arrived => "arrived",
        }
    }
}

impl rusqlite::types::FromSql for Left {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let code = value.as_str()?;
        [Self::Unsent, Self::HandedOut, Self::Arrived]
            .into_iter()
            .find(|left| left.code() == code)
            .ok_or(rusqlite::types::FromSqlError::InvalidType)
    }
}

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
    /// Only of an imported one that nobody has decided about yet.
    pub left: Option<Left>,
}

const COLUMNS: &str =
    "notice,subject,delivery,state,echo_seq,reason,tell,withdraw,turn_over,revision,left_as";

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
        left: row.get(10)?,
    })
}

/// # Errors
/// When the ledger cannot be read, or the notice belongs to another session.
pub fn one(db: &Connection, session: &str, notice: &str) -> Result<Option<Entry>> {
    let found = db
        .query_row(
            &format!("SELECT {COLUMNS},session FROM core_notices_rows WHERE notice=?"),
            [notice],
            |row| Ok((entry(row)?, row.get::<_, String>(11)?)),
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
        "INSERT INTO core_notices_rows VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?12,NULL,NULL,?11,?11)",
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
             turn_over=?8, revision=?10, left_as=?11, updated_at_ms=max(updated_at_ms+1,?9)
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
            seq(Some(entry.revision))?,
            entry.left.map(Left::code)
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

/// An open notice of the last Controller.
#[derive(Clone, Debug)]
pub struct Open {
    pub session: String,
    pub entry: Entry,
    pub created_at_ms: i64,
    old: Value,
}

impl Open {
    /// A column that only the main Store had.
    #[must_use]
    pub fn old(&self, column: &str) -> &Value {
        &self.old[column]
    }
}

/// Those that nobody has decided about, the oldest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn left(db: &Connection) -> Result<Vec<Open>> {
    let mut query = db.prepare(&format!(
        "SELECT {COLUMNS},session,created_at_ms,old FROM core_notices_rows
         WHERE left_as IS NOT NULL ORDER BY created_at_ms,notice"
    ))?;
    let rows = query.query_map([], |row| {
        Ok((
            entry(row)?,
            row.get::<_, String>(11)?,
            row.get(12)?,
            row.get::<_, String>(13)?,
        ))
    })?;
    rows.map(|row| {
        let (entry, session, created_at_ms, old) = row?;
        Ok(Open {
            session,
            entry,
            created_at_ms,
            old: serde_json::from_str(&old)?,
        })
    })
    .collect()
}

/// Whether the ledger has the notice with this message ID, and nobody may send it
/// from the Hub any more: it arrived, or it was decided about.
///
/// # Errors
/// When the ledger cannot be read.
pub fn past_the_hub(db: &Connection, session: &str, delivery: &str) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM core_notices_rows
               WHERE session=? AND delivery=? AND (left_as IS NULL OR left_as='arrived'))";
    Ok(db.query_row(sql, [session, delivery], |row| row.get(0))?)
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

/// Whether the notices of this kind move with this format.
#[must_use]
pub fn moves(kind: NoticeKind) -> bool {
    MOVES.iter().any(|(moves, _)| *moves == kind)
}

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
    #[sqlx(default)]
    left_as: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Imported {
    /// How far an open one is. Everything that says something else than one of the
    /// three is refused.
    fn left(&self) -> Result<Option<Left>> {
        let old: Value = serde_json::from_str(&self.old)?;
        let claim = ["dispatch_started_at_ms", "dispatch_command_id"].map(|name| !old[name].is_null());
        let quiet = self.reason.is_none();
        let echoed = self.echo_seq.is_some();
        Ok(match (self.state.as_str(), echoed, claim) {
            ("consumed" | "unknown", ..) => None,
            ("accepted", true, _) if quiet => Some(Left::Arrived),
            ("enqueued", false, [true, _]) if quiet => Some(Left::HandedOut),
            ("enqueued", false, [false, false]) if quiet => {
                // The session knows it by one ID, which is also that of its prompt.
                ensure!(self.delivery == self.notice, "its prompt has another ID");
                Some(Left::Unsent)
            }
            (state, ..) => bail!("nothing in the ledger means {state} like this"),
        })
    }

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
        &store.moved.notices.place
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
        let mut rows = rows
            .into_iter()
            .map(Imported::normal)
            .collect::<Result<Vec<_>>>()?;
        for row in &mut rows {
            let refused = || format!("the notice {} cannot move", row.notice);
            let left = row.left().with_context(refused)?;
            if left == Some(Left::Unsent) {
                store.can_be_told(row).await.with_context(refused)?;
            }
            row.left_as = left.map(|left| left.code().to_owned());
        }
        rows.sort_unstable();
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Vec<Imported>> {
        let mut query = db.prepare(
            "SELECT notice,session,subject,delivery,state,echo_seq,reason,old,
                 left_as,created_at_ms,updated_at_ms FROM core_notices_rows",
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
                left_as: row.get(8)?,
                created_at_ms: row.get(9)?,
                updated_at_ms: row.get(10)?,
            })
        })?;
        let mut rows = rows.collect::<Result<Vec<_>, _>>()?;
        rows.sort_unstable();
        Ok(rows)
    }

    fn write(tx: &Tx<'_>, rows: &Vec<Imported>, at_ms: i64) -> Result<()> {
        for row in rows {
            tx.prepare_cached(
                "INSERT INTO core_notices_rows VALUES(?,?,?,?,?,?,?,NULL,NULL,0,0,?,?,?,?)",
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
                row.left_as,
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
    /// Whether a notice that no worker ever got can still be told by its row, and
    /// under its own ID.
    async fn can_be_told(&self, row: &Imported) -> Result<()> {
        let kind = NoticeKind::from_cmid(&row.notice).context("a notice of no kind")?;
        if kind == NoticeKind::Call {
            let call = self.managed_call(&row.session, &row.subject).await?;
            let over = call.is_some_and(|call| call.state.terminal());
            ensure!(over, "its call is not over");
            return Ok(());
        }
        let old: Value = serde_json::from_str(&row.old)?;
        let text = old["notice_text"].as_str().unwrap_or_default();
        ensure!(!text.is_empty(), "it has no text");
        if kind.rebindable() {
            let sent = self.notice_dispatch_provenance(&row.session, &row.delivery);
            let foreign = sent.await? == NoticeDispatchProvenance::Foreign;
            ensure!(!foreign, "a message of a client has its ID");
        }
        Ok(())
    }

    /// Move all notices into the ledger of the open Home, each as it is. `hold` keeps
    /// this process from handing one out or settling one meanwhile. Nothing is sent:
    /// the recovery of this start then decides about the open ones. From the mark on,
    /// the main Store refuses every change of the old rows.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow it. When
    /// one notice cannot be taken over as it is, none is. A failure leaves them in the
    /// main Store.
    pub async fn move_notices(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_notices_as(hold, home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_notices`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_notices_for_test(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_notices_as(hold, home, ledger, floor, &[ledger_format::NOTICES])
            .await
    }

    async fn move_notices_as(
        &self,
        hold: &NoticeHold,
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
        ensure!(hold.is_of(self), "the hold of another Store");
        if self.stay::<NoticeTables>().await?.home().is_some() {
            return Ok(());
        }
        // Before the mark, so that a refusal does not even hold anything up.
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
