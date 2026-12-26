//! Reading a session's transcript, wherever it is kept.
//!
//! The rows are in `events` of the main Store, or in the home ledger once the
//! session has moved ([`crate::transcript::import`]). The ledger decides which.
//! The main Store carries a mark for each moved session, so the old rows, which
//! stay, can never answer again: without the ledger such a session is
//! unavailable, not empty.
//!
//! A [`Transcript`] is one snapshot. All its answers describe the same moment.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use futures::TryStreamExt as _;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

use super::{StorageBackend, Store, observed_sql as sql};
use crate::actor_ledger::LocalCas;

mod abandoned;
mod anchors;
mod clears;
#[cfg(test)]
mod direct_reads;
mod forks;
mod lineage;
mod pages;
mod purges;
mod returns;
pub(crate) use returns::MainTranscriptState;

/// What a row holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An event by its `kind`, such as `turn_end`.
    Event(&'static str),
    /// A session update by its `sessionUpdate`, such as `user_message_chunk`.
    Update(&'static str),
    /// An event of a kind that this release does not know.
    Unknown,
}

/// The kinds of [`crate::agent_model::Event`].
pub(super) const EVENT_KINDS: [&str; 5] = [
    "update",
    "permission_request",
    "permission_resolved",
    "lifecycle",
    "turn_end",
];

/// A row that is there, and what this release makes of it.
#[derive(Debug)]
pub(super) enum Read {
    Row(Row),
    /// Its content is not what a row looks like here. Reading it again does not
    /// help.
    Undecodable {
        seq: u64,
        at_ms: i64,
        error: anyhow::Error,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Oldest,
    Newest,
}

/// Which rows, in which order. The default is all of them, oldest first.
#[derive(Debug, Clone)]
pub struct Find<'a> {
    pub range: Range<u64>,
    /// Any of these; empty for every row.
    pub kinds: &'a [Kind],
    /// Only rows of the prompt with this client message ID.
    pub cmid: Option<&'a str>,
    pub order: Order,
    pub limit: usize,
    /// Stop before a row that would exceed this much JSON, but not before the
    /// first one. To read a long transcript in steps, ask again from the last
    /// sequence on.
    pub bytes: usize,
    /// How much each row counts beside its JSON.
    pub row_bytes: usize,
}

impl Default for Find<'_> {
    fn default() -> Self {
        Self {
            range: 0..u64::MAX,
            kinds: &[],
            cmid: None,
            order: Order::Oldest,
            limit: usize::MAX,
            bytes: usize::MAX,
            row_bytes: 0,
        }
    }
}

/// A stored row with its JSON as it is, including a persisted `cmid`.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub seq: u64,
    pub at_ms: i64,
    pub payload: serde_json::Value,
}

/// A row without its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    pub seq: u64,
    pub at_ms: i64,
    pub event: Option<String>,
    pub update: Option<String>,
    pub cmid: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bounds {
    pub count: u64,
    pub first: Option<u64>,
    pub last: Option<u64>,
}

/// How one kind of storage names what a query needs.
struct Dialect {
    rows: &'static str,
    at: &'static str,
    event: &'static str,
    update: &'static str,
    cmid: &'static str,
    payload: &'static str,
    object: &'static str,
    /// The row that each anchor names, of session `$1` from `$2` to `$3`.
    anchors: &'static str,
}

const POSTGRES: Dialect = Dialect {
    rows: "events",
    at: "(extract(epoch FROM ts) * 1000)::bigint",
    event: "payload->>'kind'",
    update: "payload->'update'->>'sessionUpdate'",
    cmid: "(payload ->> 'cmid')",
    payload: "payload::text",
    object: "NULL::text",
    anchors: "SELECT session_id, anchor_key, seq FROM transcript_anchors",
};
const SQLITE: Dialect = Dialect {
    rows: "events",
    at: "ts_ms",
    event: "json_extract(payload, '$.kind')",
    update: "json_extract(payload, '$.update.sessionUpdate')",
    cmid: "json_extract(payload, '$.cmid')",
    payload: "payload",
    object: "CAST(NULL AS TEXT)",
    anchors: POSTGRES.anchors,
};
const LEDGER: Dialect = Dialect {
    rows: "core_transcript_rows",
    at: "created_at_ms",
    event: "event_kind",
    update: "update_kind",
    cmid: "cmid",
    payload: "payload",
    object: "object",
    anchors: "SELECT session_id, anchor_key, max(seq) AS seq FROM core_transcript_rows \
              WHERE session_id = $1 AND anchor_key IS NOT NULL AND seq >= $2 AND seq < $3 \
              GROUP BY session_id, anchor_key",
};

/// The transaction a [`Transcript`] reads in: its own, or its caller's.
enum Tx<'a, D: sqlx::Database> {
    Own(sqlx::Transaction<'static, D>),
    Lent(&'a mut D::Connection),
}

impl<D: sqlx::Database> Tx<'_, D> {
    fn connection(&mut self) -> &mut D::Connection {
        match self {
            Self::Own(tx) => &mut *tx,
            Self::Lent(connection) => connection,
        }
    }
}

enum Snapshot<'a> {
    Postgres(Tx<'a, sqlx::Postgres>),
    Sqlite(Tx<'a, sqlx::Sqlite>),
}

/// A connection to the main Store inside a transaction of the caller.
pub trait MainTransaction: private::Lend {}
impl MainTransaction for sqlx::PgConnection {}
impl MainTransaction for sqlx::SqliteConnection {}

mod private {
    use super::{Result, Snapshot, Tx, mark_key, sql};

    /// The caller's transaction. Its content is this module's own.
    pub struct Loan<'a>(pub(super) Snapshot<'a>);

    pub trait Lend: Send {
        /// `None` when the session has a mark.
        fn lend(
            &mut self,
            session_id: &str,
        ) -> impl Future<Output = Result<Option<Loan<'_>>>> + Send;
    }

    impl Lend for sqlx::PgConnection {
        // Only sessions of a SQLite Store move.
        fn lend(
            &mut self,
            _session_id: &str,
        ) -> impl Future<Output = Result<Option<Loan<'_>>>> + Send {
            std::future::ready(Ok(Some(Loan(Snapshot::Postgres(Tx::Lent(self))))))
        }
    }

    impl Lend for sqlx::SqliteConnection {
        async fn lend(&mut self, session_id: &str) -> Result<Option<Loan<'_>>> {
            let marked: bool =
                sql::query_scalar("SELECT EXISTS(SELECT 1 FROM settings WHERE key = $1)")
                    .bind(mark_key(session_id))
                    .fetch_one(&mut *self)
                    .await?;
            Ok((!marked).then_some(Loan(Snapshot::Sqlite(Tx::Lent(self)))))
        }
    }
}

/// Where a transaction of the main Store finds a transcript.
pub enum Within<'a> {
    /// In the same transaction.
    Here(Transcript<'a>),
    /// Not in this database. Finish without it, and read it with
    /// [`Store::transcript`].
    Moved,
}

/// One session's rows at one moment.
pub struct Transcript<'a> {
    pub(super) session_id: String,
    snapshot: Snapshot<'a>,
    dialect: &'static Dialect,
    /// The rows this reader may see.
    visible: Range<i64>,
    /// Where the ledger keeps large rows.
    objects: Option<LocalCas>,
}

/// Run one query on either kind of database.
macro_rules! on {
    ($snapshot:expr, $tx:ident => $body:expr) => {
        match $snapshot {
            Snapshot::Postgres(tx) => {
                let $tx = tx.connection();
                $body
            }
            Snapshot::Sqlite(tx) => {
                let $tx = tx.connection();
                $body
            }
        }
    };
}

pub(super) use anchors::MovedAnchor;
pub(super) use clears::note_clear;
pub use forks::{Changed, ForkRows, Hold};
// Here, because it uses `on`.
mod new_rows;
pub use new_rows::{NewRow, NewRows};

fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).context("negative stored sequence")
}

/// A sequence beyond the stored range is the end of it.
fn bound(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn condition(dialect: &Dialect, kinds: &[Kind], cmid: bool) -> Result<String> {
    let mut text = "session_id = $1 AND seq >= $2 AND seq < $3".to_owned();
    if cmid {
        text = format!("{text} AND {} = $4", dialect.cmid);
    }
    if kinds.is_empty() {
        return Ok(text);
    }
    // Literals, because the partial indexes name them too.
    let quoted = |name: &'static str| {
        let plain = |byte: u8| byte.is_ascii_lowercase() || byte == b'_';
        ensure!(name.bytes().all(plain), "not the name of a kind");
        Ok(format!("'{name}'"))
    };
    let (mut events, mut updates) = (Vec::new(), Vec::new());
    for kind in kinds {
        match kind {
            Kind::Event(name) => events.push(quoted(name)?),
            Kind::Update(name) => updates.push(quoted(name)?),
            Kind::Unknown => {}
        }
    }
    let known = EVENT_KINDS.map(|name| format!("'{name}'")).join(",");
    let unknown = kinds
        .contains(&Kind::Unknown)
        .then(|| format!("{0} IS NULL OR {0} NOT IN ({known})", dialect.event));
    let any = [(dialect.event, events), (dialect.update, updates)];
    let any = any.iter().filter(|(_, names)| !names.is_empty());
    let any = any.map(|(column, names)| format!("{column} IN ({})", names.join(",")));
    Ok(format!(
        "{text} AND ({})",
        any.chain(unknown).collect::<Vec<_>>().join(" OR ")
    ))
}

type Stored = (i64, i64, Option<String>, Option<String>);
/// The same behind its anchor key.
type Anchored = (String, i64, i64, Option<String>, Option<String>);

/// Read a row's content, for a large one from its Object.
async fn content(objects: Option<&LocalCas>, row: Stored) -> Result<(u64, i64, Vec<u8>)> {
    let (seq, at_ms, payload, object) = row;
    let text = match (payload, object, objects) {
        (Some(payload), _, _) => payload.into_bytes(),
        (None, Some(digest), Some(objects)) => {
            let objects = objects.clone();
            let bytes = tokio::task::spawn_blocking(move || objects.read(&digest)).await?;
            bytes.with_context(|| format!("Object of row {seq}"))?
        }
        _ => bail!("row {seq} has no content"),
    };
    Ok((unsigned(seq)?, at_ms, text))
}

fn decoded((seq, at_ms, text): (u64, i64, Vec<u8>)) -> Result<Row> {
    let payload = serde_json::from_slice(&text).with_context(|| format!("content of row {seq}"))?;
    Ok(Row {
        seq,
        at_ms,
        payload,
    })
}

impl Transcript<'_> {
    /// The sequence after the newest row, when the ledger keeps this session.
    pub(super) fn moved_to(&self) -> Option<u64> {
        self.objects
            .is_some()
            .then(|| u64::try_from(self.visible.end).unwrap_or(0))
    }

    fn range(&self, range: &Range<u64>) -> (i64, i64) {
        (
            bound(range.start).max(self.visible.start),
            bound(range.end).min(self.visible.end),
        )
    }

    fn select(&self, columns: &str, find: &Find<'_>) -> Result<String> {
        let direction = match find.order {
            Order::Oldest => "ASC",
            Order::Newest => "DESC",
        };
        let limit = bound(u64::try_from(find.limit)?);
        Ok(format!(
            "SELECT {columns} FROM {} WHERE {} ORDER BY seq {direction} LIMIT {limit}",
            self.dialect.rows,
            condition(self.dialect, find.kinds, find.cmid.is_some())?
        ))
    }

    /// The rows with their content: a page, a range, the newest of a kind, or
    /// one step through a long transcript.
    pub async fn find(&mut self, find: &Find<'_>) -> Result<Vec<Row>> {
        let rows = self.read(find).await?.into_iter();
        rows.map(|row| match row {
            Read::Row(row) => Ok(row),
            Read::Undecodable { error, .. } => Err(error),
        })
        .collect()
    }

    /// The same, but a row that this release cannot decode is an answer. An
    /// error means that the rows could not be read now.
    pub(super) async fn read(&mut self, find: &Find<'_>) -> Result<Vec<Read>> {
        let Dialect {
            at,
            payload,
            object,
            ..
        } = self.dialect;
        let query = self.select(&format!("seq, {at}, {payload}, {object}"), find)?;
        let (from, before) = self.range(&find.range);
        let objects = self.objects.as_ref();
        on!(&mut self.snapshot, tx => {
            let mut select = sql::query_as::<_, Stored>(&query)
                .bind(&self.session_id)
                .bind(from)
                .bind(before);
            if let Some(cmid) = find.cmid {
                select = select.bind(cmid);
            }
            let mut stored = select.fetch(&mut *tx);
            let (mut rows, mut bytes) = (Vec::new(), 0_usize);
            while let Some(row) = stored.try_next().await.context("read transcript rows")? {
                let row = content(objects, row).await?;
                bytes = bytes.saturating_add(row.2.len() + find.row_bytes);
                if bytes > find.bytes && !rows.is_empty() {
                    break;
                }
                let (seq, at_ms) = (row.0, row.1);
                rows.push(match decoded(row) {
                    Ok(row) => Read::Row(row),
                    Err(error) => Read::Undecodable { seq, at_ms, error },
                });
            }
            Ok(rows)
        })
    }

    /// The same rows without their content. `bytes` has no effect.
    pub async fn outline(&mut self, find: &Find<'_>) -> Result<Vec<Outline>> {
        type Labels = (i64, i64, Option<String>, Option<String>, Option<String>);
        let Dialect {
            at,
            event,
            update,
            cmid,
            ..
        } = self.dialect;
        let query = self.select(&format!("seq, {at}, {event}, {update}, {cmid}"), find)?;
        let (from, before) = self.range(&find.range);
        let rows: Vec<Labels> = on!(&mut self.snapshot, tx => {
            let mut select = sql::query_as(&query)
                .bind(&self.session_id)
                .bind(from)
                .bind(before);
            if let Some(cmid) = find.cmid {
                select = select.bind(cmid);
            }
            select.fetch_all(&mut *tx).await.context("read transcript outline")?
        });
        rows.into_iter()
            .map(|(seq, at_ms, event, update, cmid)| {
                Ok(Outline {
                    seq: unsigned(seq)?,
                    at_ms,
                    event,
                    update,
                    cmid,
                })
            })
            .collect()
    }

    /// Whether a newer release may have written rows that this one reads.
    pub(super) fn in_ledger(&self) -> bool {
        self.objects.is_some()
    }

    pub async fn row(&mut self, seq: u64) -> Result<Option<Row>> {
        let one = Find {
            range: seq..seq.saturating_add(1),
            ..Find::default()
        };
        Ok(self.find(&one).await?.pop())
    }

    /// How many rows there are in `range`, and the first and the last.
    pub async fn bounds(&mut self, range: Range<u64>) -> Result<Bounds> {
        let query = format!(
            "SELECT count(*), min(seq), max(seq) FROM {} WHERE {}",
            self.dialect.rows,
            condition(self.dialect, &[], false)?
        );
        let (from, before) = self.range(&range);
        let (count, first, last): (i64, Option<i64>, Option<i64>) = on!(&mut self.snapshot, tx => {
            sql::query_as(&query)
                .bind(&self.session_id)
                .bind(from)
                .bind(before)
                .fetch_one(&mut *tx)
                .await
                .context("count transcript rows")?
        });
        Ok(Bounds {
            count: unsigned(count)?,
            first: first.map(unsigned).transpose()?,
            last: last.map(unsigned).transpose()?,
        })
    }

    /// The row that `key` names now.
    pub async fn anchor(&mut self, key: &str) -> Result<Option<Row>> {
        let found = self.anchors("a.anchor_key = $4", key, 0, 1).await?;
        Ok(found.into_iter().next().map(|(_, row)| row))
    }

    /// The rows that the keys with this prefix name, from sequence `from` on.
    pub async fn anchored(
        &mut self,
        prefix: &str,
        from: u64,
        limit: usize,
    ) -> Result<Vec<(String, Row)>> {
        let begins = "substr(a.anchor_key, 1, length(CAST($4 AS TEXT))) = CAST($4 AS TEXT)";
        self.anchors(begins, prefix, from, limit).await
    }

    async fn anchors(
        &mut self,
        matches: &str,
        key: &str,
        from: u64,
        limit: usize,
    ) -> Result<Vec<(String, Row)>> {
        let Dialect {
            rows,
            at,
            payload,
            object,
            anchors,
            ..
        } = self.dialect;
        // An anchor without a row is a mark of its writer.
        let query = format!(
            "SELECT a.anchor_key, e.seq, {at}, {payload}, {object} FROM ({anchors}) a \
             JOIN {rows} e ON e.session_id = a.session_id AND e.seq = a.seq \
             WHERE a.session_id = $1 AND a.seq >= $2 AND a.seq < $3 AND {matches} \
             ORDER BY a.seq LIMIT {}",
            bound(u64::try_from(limit)?)
        );
        let (from, before) = self.range(&(from..u64::MAX));
        let stored: Vec<Anchored> = on!(&mut self.snapshot, tx => {
            sql::query_as(&query)
                .bind(&self.session_id)
                .bind(from)
                .bind(before)
                .bind(key)
                .fetch_all(&mut *tx)
                .await
                .context("read anchored transcript rows")?
        });
        let mut found = Vec::with_capacity(stored.len());
        for (key, seq, at_ms, payload, object) in stored {
            let row = content(self.objects.as_ref(), (seq, at_ms, payload, object)).await?;
            found.push((key, decoded(row)?));
        }
        Ok(found)
    }
}

/// The ledger as this process reads it: over connections of its own, which work
/// before the Home opens and hold nothing of its writer.
struct Home {
    pool: SqlitePool,
    objects: LocalCas,
    /// Whether any session may have moved.
    in_use: AtomicBool,
    /// Whether the ledger has told what moved, so that `in_use` says it.
    asked: AtomicBool,
    /// Holds the rows that forks show.
    forks: forks::Holds,
}

#[derive(Default)]
pub(super) struct Place(
    OnceLock<Home>,
    /// What changes while a transcript is copied.
    pub(super) super::transcript_watch::Watched,
);

/// Who reads.
#[derive(Clone, Copy)]
enum As<'a> {
    Session,
    Fork(&'a str),
}

/// The mark of one session in the main Store: a private key beside the Hub's
/// settings, as in `creation_receipts`.
fn mark_key(session_id: &str) -> String {
    format!("transcript_ledger:session:{session_id}")
}
/// The last commit of the move may have happened. The ledger tells.
const MOVING: &str = "\"moving\"";
const MOVED: &str = "\"moved\"";

/// Whether the rows of the session in this Store are only old ones.
///
/// # Errors
/// While a move is not finished, because only the ledger can tell then.
pub(super) async fn has_moved(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
) -> Result<bool> {
    let mark: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
        .bind(mark_key(session_id))
        .fetch_optional(&mut **tx)
        .await
        .context("ask where the transcript is")?;
    ensure!(
        mark.as_deref().is_none_or(|mark| mark == MOVED),
        "transcript_unavailable: {session_id} is being moved"
    );
    Ok(mark.is_some())
}

async fn has_transcripts(tx: &mut sqlx::Transaction<'static, sqlx::Sqlite>) -> Result<bool> {
    let installed = sql::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema \
         WHERE type = 'table' AND name = 'core_transcript_sessions')",
    );
    Ok(installed.fetch_one(&mut **tx).await?)
}

/// The rows of a moved session that this reader may see. `None` when the ledger
/// does not keep the session's transcript.
async fn kept(
    tx: &mut sqlx::Transaction<'static, sqlx::Sqlite>,
    session_id: &str,
    reader: As<'_>,
) -> Result<Option<Range<i64>>> {
    if !has_transcripts(tx).await? {
        return Ok(None);
    }
    let session: Option<(i64, i64, bool)> = sql::query_as(
        "SELECT cleared_before, next_seq, deleted_at_ms IS NOT NULL \
         FROM core_transcript_sessions WHERE session_id = $1 AND NOT importing",
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((cleared, next, deleted)) = session else {
        return Ok(None);
    };
    match reader {
        // Only a purge deletes it. A session that is here again came with an
        // older main Store, and must not look like an empty one.
        As::Session if deleted => Ok(None),
        As::Session => Ok(Some(cleared..next)),
        As::Fork(fork) => {
            let held: Option<(i64, i64)> = sql::query_as(
                "SELECT from_seq, before_seq FROM core_transcript_forks \
                 WHERE session_id = $1 AND fork_id = $2",
            )
            .bind(session_id)
            .bind(fork)
            .fetch_optional(&mut **tx)
            .await?;
            let (from, before) =
                held.with_context(|| format!("{fork} reads no rows of {session_id}"))?;
            Ok(Some(from..before))
        }
    }
}

/// Whether the ledger under `home` keeps any transcript. Creates nothing.
fn any_moved(home: &Path) -> Result<bool> {
    use rusqlite::{Connection, OpenFlags};
    let path = home.join("home.sqlite3");
    if !path.try_exists()? {
        return Ok(false);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let yes = |query| db.query_row(query, [], |row| row.get::<_, bool>(0));
    Ok(yes("SELECT EXISTS(SELECT 1 FROM sqlite_schema \
             WHERE type='table' AND name='core_transcript_sessions')")?
        && yes("SELECT EXISTS(SELECT 1 FROM core_transcript_sessions WHERE NOT importing)")?)
}

/// Every image that the ledger under `home` names. It is opened for this and
/// not kept, and a ledger without transcripts is an error: somebody noted that
/// it has them.
fn images_in(home: &Path) -> Result<std::collections::HashSet<String>> {
    use rusqlite::{Connection, OpenFlags};
    let path = home.join("home.sqlite3");
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    images(&db)
}

/// The images that any stored row or decision names. The collector has to keep
/// them, and must not run when this fails. It fails while an import is
/// unfinished, because the ledger then holds only a part of a transcript.
pub fn images(db: &rusqlite::Connection) -> Result<std::collections::HashSet<String>> {
    let importing: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_transcript_sessions WHERE importing)",
        [],
        |row| row.get(0),
    )?;
    ensure!(!importing, "an import is unfinished");
    let mut query = db.prepare(
        "SELECT name FROM core_transcript_images UNION SELECT name FROM core_transcript_inbox_images",
    )?;
    let names = query.query_map([], |row| row.get(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

/// The rows in `events` that this reader may see.
macro_rules! main_rows {
    ($tx:expr, $session:expr, $reader:expr) => {
        match $reader {
            As::Session => 0..i64::MAX,
            As::Fork(fork) => {
                // A sealed or detached edge reads archived rows, not these.
                let before: Option<i64> = sql::query_scalar(
                    "SELECT max(before_seq) FROM session_lineage_edges \
                     WHERE parent_session_id = $1 AND child_session_id = $2 \
                     AND segment_id IS NULL AND NOT display_detached",
                )
                .bind($session)
                .bind(fork)
                .fetch_one(&mut **$tx)
                .await?;
                0..before.with_context(|| format!("{fork} reads no rows of {}", $session))?
            }
        }
    };
}

impl Store {
    pub async fn durable_session_events_after(
        &self,
        session_id: &str,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<(i64, serde_json::Value)>> {
        let page = Find {
            range: u64::try_from(after_seq.saturating_add(1)).unwrap_or(0)..u64::MAX,
            limit: usize::try_from(limit)?,
            ..Find::default()
        };
        let rows = self.transcript(session_id).await?.find(&page).await?;
        rows.into_iter()
            .map(|row| Ok((i64::try_from(row.seq)?, row.payload)))
            .collect()
    }

    /// Say where the Home's ledger is, before anything reads a transcript.
    /// Until then a moved session is unavailable. It also is while the ledger
    /// cannot be read; the marks tell which sessions that concerns.
    pub async fn locate_transcripts(&self, home: PathBuf) -> Result<()> {
        let look = home.clone();
        let found = tokio::task::spawn_blocking(move || any_moved(&look)).await?;
        if let Err(error) = &found {
            tracing::error!(error = %format!("{error:#}"), "the ledger cannot be read; sessions that moved to it are unavailable");
        }
        let options = SqliteConnectOptions::new()
            .filename(home.join("home.sqlite3"))
            .read_only(true)
            .create_if_missing(false)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(5))
            // One that failed on a damaged file must not outlive its repair.
            .before_acquire(|db, _| {
                Box::pin(async move {
                    let look = sql::query("SELECT count(*) FROM sqlite_schema");
                    Ok(look.execute(db).await.is_ok())
                })
            })
            .connect_lazy_with(options);
        let images = home.clone();
        self.read_ledger_images_with(move || images_in(&images));
        let home = Home {
            pool,
            objects: LocalCas::reader(&home),
            asked: AtomicBool::new(found.is_ok()),
            in_use: AtomicBool::new(found.unwrap_or(false)),
            forks: forks::Holds::default(),
        };
        ensure!(
            self.transcripts.0.set(home).is_ok(),
            "the ledger is already located"
        );
        Ok(())
    }

    /// The session's own transcript, from its last clear on.
    pub async fn transcript(&self, session_id: &str) -> Result<Transcript<'static>> {
        self.open_transcript(session_id, As::Session).await
    }

    /// The session's transcript inside a transaction of the main Store, so that
    /// the caller reads its own writes and commits together with what it read:
    /// `Store::transcript_in(&mut *tx, session)`.
    ///
    /// Any mark counts as moved. A mark whose move never happened is gone after
    /// the next [`Store::settle_transcript_marks`].
    pub async fn transcript_in<'a, C: MainTransaction>(
        tx: &'a mut C,
        session_id: &str,
    ) -> Result<Within<'a>> {
        let found = tx.lend(session_id).await;
        let Some(private::Loan(snapshot)) = found.context("ask where the transcript is")? else {
            return Ok(Within::Moved);
        };
        let dialect = match &snapshot {
            Snapshot::Postgres(_) => &POSTGRES,
            Snapshot::Sqlite(_) => &SQLITE,
        };
        Ok(Within::Here(Transcript {
            session_id: session_id.to_owned(),
            snapshot,
            dialect,
            visible: 0..i64::MAX,
            objects: None,
        }))
    }

    /// The connections to the ledger that are open, and those nobody holds.
    #[cfg(test)]
    pub(crate) fn ledger_connections(&self) -> (usize, usize) {
        let home = self.transcripts.0.get().expect("located");
        (home.pool.size() as usize, home.pool.num_idle())
    }

    /// Make the marks say what the ledger says: after a crash during a move, and
    /// after a restore of only one of the two databases. Call it at start, after
    /// [`Store::locate_transcripts`] and before any transaction reads or writes
    /// a transcript. It never removes the mark of a session that had moved, so
    /// one that this ledger lacks stays unavailable.
    pub async fn settle_transcript_marks(&self) -> Result<()> {
        let (StorageBackend::Sqlite(_), Some(home)) = (&self.backend, self.transcripts.0.get())
        else {
            return Ok(());
        };
        let marks = self.transcript_marks().await?;
        let asked = home.asked.load(Ordering::Acquire);
        if asked && marks.is_empty() && !home.in_use.load(Ordering::Acquire) {
            return Ok(());
        }
        // Readers take a connection of the main Store first and one of the ledger
        // then, so nothing here may wait for the main Store with one of the ledger.
        let moved: Vec<String> = {
            let mut ledger = sql::begin(&home.pool).await.context("open the ledger")?;
            if has_transcripts(&mut ledger).await? {
                sql::query_scalar(
                    "SELECT session_id FROM core_transcript_sessions WHERE NOT importing",
                )
                .fetch_all(&mut *ledger)
                .await?
            } else {
                Vec::new()
            }
        };
        let mut unsettled: std::collections::HashSet<String> = moved.into_iter().collect();
        for (id, value) in marks {
            let moved = unsettled.contains(&id);
            if value == MOVED {
                unsettled.remove(&id);
            } else if moved {
                self.mark_transcript(&id, true).await?;
                unsettled.remove(&id);
            } else if value == returns::RETURNING {
                self.finish_return(&id).await?;
            } else {
                self.unmark_transcript(&id).await?;
            }
        }
        for id in unsettled {
            if self.has_returned(&id).await? {
                tracing::error!(
                    session_id = id,
                    "this ledger is older than the return of the transcript"
                );
                continue;
            }
            self.mark_transcript(&id, true).await?;
        }
        home.asked.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) async fn transcript_marked(&self, session_id: &str) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(false);
        };
        sql::query_scalar("SELECT EXISTS(SELECT 1 FROM settings WHERE key = $1)")
            .bind(mark_key(session_id))
            .fetch_one(&db.pool)
            .await
            .context("ask where the transcript is")
    }

    /// Every session of this Store that may be in the ledger: with a mark, or
    /// known to the ledger that was located. None when that ledger is missing or keeps no
    /// transcripts.
    pub(super) async fn sessions_beside_main(&self) -> Result<BTreeSet<String>> {
        let marks = self.transcript_marks().await?;
        let mut sessions: BTreeSet<_> = marks.into_iter().map(|(id, _)| id).collect();
        if let Some(home) = self.transcripts.0.get() {
            ensure!(
                home.asked.load(Ordering::Acquire),
                "the ledger cannot be read"
            );
            if home.in_use.load(Ordering::Acquire) {
                let mut ledger = sql::begin(&home.pool).await.context("open the ledger")?;
                let moved: Vec<String> = sql::query_scalar(
                    "SELECT session_id FROM core_transcript_sessions WHERE NOT importing",
                )
                .fetch_all(&mut *ledger)
                .await?;
                sessions.extend(moved);
            }
        }
        if let StorageBackend::Sqlite(db) = &self.backend
            && !sessions.is_empty()
        {
            let here: Vec<String> = sql::query_scalar("SELECT id FROM sessions")
                .fetch_all(&db.pool)
                .await
                .context("list the sessions")?;
            let here: BTreeSet<_> = here.into_iter().collect();
            sessions.retain(|id| here.contains(id));
        }
        Ok(sessions)
    }

    /// The sessions with a mark, and what it says.
    pub(super) async fn transcript_marks(&self) -> Result<Vec<(String, String)>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Vec::new());
        };
        let marks: Vec<(String, String)> =
            sql::query_as("SELECT key, value FROM settings WHERE substr(key, 1, length($1)) = $1")
                .bind(mark_key(""))
                .fetch_all(&db.pool)
                .await
                .context("read the marks of moved transcripts")?;
        let marks = marks.into_iter();
        Ok(marks
            .map(|(key, value)| (key[mark_key("").len()..].to_owned(), value))
            .collect())
    }

    /// The rows of `session_id` that its fork `fork` shows as its beginning.
    /// They stay readable when `session_id` is cleared or deleted.
    pub async fn forked_transcript(
        &self,
        session_id: &str,
        fork: &str,
    ) -> Result<Transcript<'static>> {
        self.open_transcript(session_id, As::Fork(fork)).await
    }

    async fn open_transcript(
        &self,
        session_id: &str,
        reader: As<'_>,
    ) -> Result<Transcript<'static>> {
        let db = match &self.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin_with(&db.pool, "BEGIN ISOLATION LEVEL REPEATABLE READ")
                    .await
                    .context("open transcript")?;
                let visible = main_rows!(&mut tx, session_id, reader);
                return Ok(Transcript {
                    session_id: session_id.to_owned(),
                    snapshot: Snapshot::Postgres(Tx::Own(tx)),
                    dialect: &POSTGRES,
                    visible,
                    objects: None,
                });
            }
            StorageBackend::Sqlite(db) => db,
        };
        // A move marks the session before it commits, so without a mark these
        // rows are the transcript.
        let (mut main, moved) = self.main_or_ledger(db, session_id, reader).await?;
        if let Some(moved) = moved {
            return Ok(moved);
        }
        let visible = main_rows!(&mut main, session_id, reader);
        Ok(Transcript {
            session_id: session_id.to_owned(),
            snapshot: Snapshot::Sqlite(Tx::Own(main)),
            dialect: &SQLITE,
            visible,
            objects: None,
        })
    }

    /// The transcript for this reader, only when the ledger keeps it.
    async fn if_in_ledger(
        &self,
        session_id: &str,
        reader: As<'_>,
    ) -> Result<Option<Transcript<'static>>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(None);
        };
        Ok(self.main_or_ledger(db, session_id, reader).await?.1)
    }

    /// The transcript when the ledger keeps it, and a snapshot of the main Store
    /// that says so or has it.
    async fn main_or_ledger(
        &self,
        db: &super::SqliteStorage,
        session_id: &str,
        reader: As<'_>,
    ) -> Result<(
        sqlx::Transaction<'static, sqlx::Sqlite>,
        Option<Transcript<'static>>,
    )> {
        let mut again = true;
        loop {
            // The first read begins the snapshot.
            let mut main = sql::begin(&db.pool).await.context("open transcript")?;
            match self.moved_transcript(&mut main, session_id, reader).await {
                Ok(moved) => return Ok((main, moved)),
                // Between the two snapshots the ledger can give it up.
                Err(error) if again => {
                    tracing::debug!(session_id, error = %format!("{error:#}"), "look again");
                    again = false;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// `None` when the rows in `main` are the transcript.
    async fn moved_transcript(
        &self,
        main: &mut sqlx::Transaction<'static, sqlx::Sqlite>,
        session_id: &str,
        reader: As<'_>,
    ) -> Result<Option<Transcript<'static>>> {
        let mark: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(mark_key(session_id))
            .fetch_optional(&mut **main)
            .await
            .context("ask where the transcript is")?;
        // Before the ledger's snapshot begins: a Clear that ends in between is in
        // the ledger then.
        let cleared: Option<String> =
            sql::query_scalar("SELECT value FROM settings WHERE key = $1")
                .bind(clears::clear_key(session_id))
                .fetch_optional(&mut **main)
                .await
                .context("ask for a pending Clear")?;
        let returned: bool =
            sql::query_scalar("SELECT EXISTS(SELECT 1 FROM settings WHERE key = $1)")
                .bind(returns::returned_key(session_id))
                .fetch_one(&mut **main)
                .await
                .context("ask whether the transcript came back")?;
        let home = self.transcripts.0.get();
        let home = home.filter(|home| mark.is_some() || home.in_use.load(Ordering::Acquire));
        if let Some(home) = home {
            let mut ledger = sql::begin(&home.pool).await.context("open the ledger")?;
            if let Some(mut visible) = kept(&mut ledger, session_id, reader).await? {
                ensure!(
                    mark.is_some() || !returned,
                    "transcript_unavailable: {session_id} came back, and this ledger is older"
                );
                if matches!(reader, As::Session)
                    && let Some(from) = cleared
                {
                    // The ledger may not have cleared them yet.
                    let from = from.parse().context("read a pending Clear")?;
                    visible.start = visible.start.max(from).min(visible.end);
                }
                return Ok(Some(Transcript {
                    session_id: session_id.to_owned(),
                    snapshot: Snapshot::Sqlite(Tx::Own(ledger)),
                    dialect: &LEDGER,
                    visible,
                    objects: Some(home.objects.clone()),
                }));
            }
        }
        // Only the ledger can tell that a move did not happen.
        ensure!(
            mark.is_none() || (home.is_some() && mark.as_deref() != Some(MOVED)),
            "transcript_unavailable: {session_id} has moved to a ledger that does not have it here"
        );
        Ok(None)
    }

    /// Mark the session before the commit that moves it, and `done` after it.
    pub(crate) async fn mark_transcript(&self, session_id: &str, done: bool) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("the ledger takes transcripts only from SQLite");
        };
        sql::query(
            "INSERT INTO settings(key, value, updated_at_ms) VALUES ($1, $2, $3) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, \
             updated_at_ms = excluded.updated_at_ms",
        )
        .bind(mark_key(session_id))
        .bind(if done { MOVED } else { MOVING })
        .bind(chrono::Utc::now().timestamp_millis())
        .execute(&db.pool)
        .await
        .context("mark the moved transcript")?;
        if done {
            // It moved again after a return.
            sql::query("DELETE FROM settings WHERE key = $1")
                .bind(returns::returned_key(session_id))
                .execute(&db.pool)
                .await
                .context("forget an earlier return")?;
        }
        if let Some(home) = self.transcripts.0.get() {
            home.in_use.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// The session did not move. Only the ledger can tell.
    pub(crate) async fn unmark_transcript(&self, session_id: &str) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(());
        };
        sql::query("DELETE FROM settings WHERE key = $1")
            .bind(mark_key(session_id))
            .execute(&db.pool)
            .await
            .context("remove the mark of a transcript")?;
        Ok(())
    }
}
