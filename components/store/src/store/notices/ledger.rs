//! The rows of the actor `notices:<session>`, and their import from the main
//! Store.

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, Row, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::rules::Notice;
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    agent_model::NoticeKind,
    ledger_format,
    store::{
        NoticeDeliveryState as State, NoticeDispatchProvenance, StorageBackend, Store,
        ledger_place::{Back, Domain, Place, Table, with},
        managed_calls::{kind_key, kind_table, trusted_origin_list},
        observed_sql as sql,
    },
};

pub struct NoticeTables;

impl CoreTables for NoticeTables {
    const NAME: &'static str = "notices";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_notices_rows(
            notice TEXT NOT NULL,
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
            -- JSON: what the next session needs to be told the same. Only until the
            -- row is settled, and never of a reminder.
            kept TEXT,
            -- JSON: how far it is on its way to the session that took over.
            moving TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            -- One that a session never got has a row in the next session too.
            PRIMARY KEY(session, notice),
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
    pub kept: Option<Kept>,
    pub moving: Option<Moving>,
}

/// What a session needs to be told a notice that another one never got.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub text: String,
    /// Who the agent hears it from, as the rules of a session write it.
    pub source: Value,
    /// The sessions that had it before.
    pub had: Vec<String>,
}

/// How far a notice is on its way to another session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Moving {
    /// The session was asked for it.
    Asked,
    /// The session gave it back, and there is nobody who may have it. It was
    /// certainly not sent.
    Held,
    /// It belongs to that session now, for good.
    To(String),
}

const COLUMNS: &str =
    "notice,subject,delivery,state,echo_seq,reason,tell,withdraw,turn_over,revision,left_as,
     kept,moving";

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
        kept: json(row, 11)?,
        moving: json(row, 12)?,
    })
}

fn json<T: DeserializeOwned>(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<T>> {
    let text: Option<String> = row.get(at)?;
    let value = text.as_deref().map(serde_json::from_str).transpose();
    value.map_err(|error| {
        let kind = rusqlite::types::Type::Text;
        rusqlite::Error::FromSqlConversionFailure(at, kind, error.into())
    })
}

fn text(value: Option<&impl Serialize>) -> Result<Option<String>> {
    Ok(value.map(serde_json::to_string).transpose()?)
}

/// # Errors
/// When the ledger cannot be read.
pub fn one(db: &Connection, session: &str, notice: &str) -> Result<Option<Entry>> {
    let sql = format!("SELECT {COLUMNS} FROM core_notices_rows WHERE session=? AND notice=?");
    Ok(db.query_row(&sql, [session, notice], entry).optional()?)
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

/// The sessions with a notice that waits for a row, or only for the end of the
/// transcript, unless `all`.
pub(super) fn to_look_at(db: &Connection, all: bool) -> Result<Vec<String>> {
    let mut query = db.prepare(
        "SELECT DISTINCT session FROM core_notices_rows
         WHERE state<>'consumed'
             AND (state='enqueued' AND turn_over=1 OR ?1 AND state IN ('enqueued','accepted'))
         ORDER BY session",
    )?;
    let all = query.query_map([all], |row| row.get(0))?;
    Ok(all.collect::<Result<_, _>>()?)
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
        "INSERT INTO core_notices_rows VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?12,NULL,NULL,?13,?14,?11,?11)",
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
            seq(Some(entry.revision))?,
            text(entry.kept.as_ref())?,
            text(entry.moving.as_ref())?
        ],
    )?;
    Ok(())
}

/// # Errors
/// When the session has no such notice.
pub fn update(tx: &Tx<'_>, session: &str, entry: &Entry, at_ms: i64) -> Result<()> {
    let changed = tx.execute(
        "UPDATE core_notices_rows SET state=?3, echo_seq=?4, reason=?5, tell=?6, withdraw=?7,
             turn_over=?8, revision=?10, left_as=?11, kept=?12, moving=?13,
             updated_at_ms=max(updated_at_ms+1,?9)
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
            entry.left.map(Left::code),
            text(entry.kept.as_ref())?,
            text(entry.moving.as_ref())?
        ],
    )?;
    ensure!(changed == 1, "unknown notice");
    Ok(())
}

/// When the row last changed.
///
/// # Errors
/// When the ledger cannot be read.
pub fn changed_at(db: &Connection, session: &str, notice: &str) -> Result<Option<i64>> {
    let sql = "SELECT updated_at_ms FROM core_notices_rows WHERE notice=? AND session=?";
    Ok(db
        .query_row(sql, [notice, session], |row| row.get(0))
        .optional()?)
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
            row.get::<_, String>(13)?,
            row.get(14)?,
            row.get::<_, String>(15)?,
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
pub(super) const MOVES: [(NoticeKind, &str); 5] = [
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
        let claim =
            ["dispatch_started_at_ms", "dispatch_command_id"].map(|name| !old[name].is_null());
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
        let old: std::collections::BTreeMap<String, Value> = serde_json::from_str(&self.old)?;
        self.old = serde_json::to_string(&old)?;
        Ok(self)
    }
}

impl Domain for NoticeTables {
    const FORMAT: u32 = ledger_format::WORK;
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
        store.every_copy_has_a_row().await?;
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
                "INSERT INTO core_notices_rows VALUES(?,?,?,?,?,?,?,NULL,NULL,0,0,?,?,NULL,NULL,?,?)",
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

/// The columns that only the main Store has, for a notice that an actor wrote. They
/// say what `reads` says of it. Its text is gone, because the session has had it.
fn others(kind: NoticeKind, row: &Imported) -> Result<Value> {
    let mut all = json!({
        "dispatch_started_at_ms": null,
        "dispatch_command_id": null,
        "dispatch_worker_epoch": null,
        "last_undelivered_key": null,
    });
    if kind != NoticeKind::Call {
        all["clear_generation"] = 0.into();
        all["notice_text"] = "".into();
    }
    if kind.rebindable() {
        let other = (row.delivery != row.notice).then(|| row.delivery.clone());
        all["delivery_cmid"] = other.into();
    }
    match kind {
        NoticeKind::Call => all["call_id"] = row.subject.clone().into(),
        NoticeKind::BackgroundCommand => all["command_id"] = row.subject.clone().into(),
        NoticeKind::Workflow => all["workflow_id"] = row.subject.clone().into(),
        NoticeKind::Approval => {
            let outcome = row.notice.rsplit_once(':');
            let (_, outcome) = outcome.context("an approval notice without an outcome")?;
            all["approval_id"] = row.subject.clone().into();
            all["outcome"] = outcome.into();
        }
        NoticeKind::Peer => {
            all["notice_kind"] = super::reads::kind_of(&row.notice).code().into();
            all["membership_available"] = 0.into();
            all["member_keys_json"] = "[]".into();
            all["startup_failure_json"] = Value::Null;
        }
        NoticeKind::Subagent | NoticeKind::Swarm => bail!("a notice of a kind that stays"),
    }
    Ok(all)
}

impl Back for NoticeTables {
    const TABLES: &'static [&'static str] = &["core_notices_rows", "core_notices_moved"];

    fn for_main(db: &Connection) -> Result<Vec<Imported>> {
        // One that went to another session has its row there.
        let mut query =
            db.prepare("SELECT session,notice FROM core_notices_rows WHERE moving LIKE '{%'")?;
        let gone = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let gone: std::collections::HashSet<(String, String)> = gone.collect::<Result<_, _>>()?;
        let mut rows = Vec::new();
        for mut row in Self::read(db)? {
            if gone.contains(&(row.session.clone(), row.notice.clone())) {
                continue;
            }
            let over = matches!(row.state.as_str(), "consumed" | "unknown");
            ensure!(
                over && row.left_as.is_none(),
                "the notice {} is not over",
                row.notice
            );
            let kind = NoticeKind::from_cmid(&row.notice).context("a notice of no kind")?;
            if row.old.is_empty() {
                row.old = others(kind, &row)?.to_string();
            }
            if kind == NoticeKind::Peer {
                row.subject.clone_from(&row.notice);
            }
            rows.push(row.normal()?);
        }
        rows.sort_unstable();
        Ok(rows)
    }

    fn tables(rows: &Vec<Imported>) -> Result<Vec<Table>> {
        let mut all = Vec::new();
        for (kind, _) in MOVES {
            let own = rows
                .iter()
                .filter(|row| NoticeKind::from_cmid(&row.notice) == Some(kind));
            let own = own.map(|row| {
                let common = json!({
                    "completion_id": row.notice,
                    "parent_session_id": row.session,
                    "state": row.state,
                    "echo_seq": row.echo_seq,
                    "reason": row.reason,
                    "created_at_ms": row.created_at_ms,
                    "updated_at_ms": row.updated_at_ms,
                });
                with(serde_json::from_str::<Value>(&row.old)?, &common)
            });
            all.push(Table {
                name: kind_table(kind),
                key: &["completion_id"],
                kept: &[],
                rows: own.collect::<Result<_>>()?,
            });
        }
        Ok(all)
    }
}

impl Store {
    /// A queue may have copies of notices, as the last Controller left them. Without a
    /// row nobody would ever decide about such a copy, and the messages behind it would
    /// wait for ever.
    async fn every_copy_has_a_row(&self) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only the notices of a SQLite Store move")
        };
        for (kind, _) in MOVES {
            // A client may have used such an ID for a message of its own.
            let ours = if kind.rebindable() {
                let origins = trusted_origin_list(kind);
                format!("AND json_extract(row.value,'$.origin') IN ({origins})")
            } else {
                String::new()
            };
            let alone = format!(
                "SELECT json_extract(row.value,'$.cmid') AS copy
                 FROM sessions s, json_each(s.queue) row
                 WHERE s.deleted_at_ms IS NULL AND instr(copy,$1)=1 {ours}
                     AND NOT EXISTS(SELECT 1 FROM {} notice
                         WHERE notice.parent_session_id=s.id AND {}=copy)
                 LIMIT 1",
                kind_table(kind),
                kind_key(kind, Some("notice")),
            );
            let alone: Option<String> = sql::query_scalar(&alone)
                .bind(kind.prefix())
                .fetch_optional(&db.pool)
                .await?;
            if let Some(copy) = alone {
                bail!("the queued notice {copy} has no row");
            }
        }
        Ok(())
    }

    /// Whether a notice that no worker ever got can still be told by its row, and
    /// under its own ID.
    async fn can_be_told(&self, row: &Imported) -> Result<()> {
        let kind = NoticeKind::from_cmid(&row.notice).context("a notice of no kind")?;
        if kind == NoticeKind::Call {
            let call = self
                .managed_call_in_main(&row.session, &row.subject)
                .await?;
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
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;
