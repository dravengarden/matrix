//! Parts of the main Store of which each session moves by itself, there and back.
//!
//! Each session has a mark in the main Store and a row in the ledger, both with the
//! generation of its last move. Together they tell where it is after any crash. If they
//! do not belong together, because one file was put back from a copy, only this session
//! is in doubt until a person chooses, see `settle`. No other session waits for that, and
//! no start. `ledger_place` does the same for a part that moves as a whole.
use std::{
    collections::BTreeSet,
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::OptionalExtension as _;
use serde_json::Value;
use tokio::{sync::RwLock, task::spawn_blocking};

#[cfg(any(test, feature = "test-support"))]
use super::preferences::faults;
use super::{
    StorageBackend, Store,
    ledger_place::{ANOTHER_MOVE, DROP_MARK, MARKS, OLDER_COPY, PUT_MARK},
    observed_sql as sql,
    session_lineage::purge_list,
    session_presence::LOOK,
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    file_origin::{has_table, ledger_restored_since, recorded_restore},
    ledger_format,
};

pub mod session_context_home;
mod settle;

#[cfg(test)]
pub(in crate::store) mod choice_tests;
#[cfg(test)]
pub(in crate::store) mod model_tests;

/// What such a part has to say. `model_tests.rs` has a small one with all of it.
pub(in crate::store) trait SessionDomain: CoreTables {
    const FORMAT: u32;
    /// What shows a person how to settle it once a session is in doubt.
    const COMMAND: &'static str;
    /// What holds after either choice, for the person who chooses.
    const AFTER: &'static str;
    /// The tables of the main Store with its rows, and the SQL that gives the session of a
    /// row, where `{}` stands for the row. It is NULL for a row that is not of this part.
    /// Nobody changes such a row while the ledger has the session.
    const MAIN: &'static [(&'static str, &'static str)];
    /// The tables cascade on session deletion. Refuse standalone deletes
    /// after the move too, while still allowing that cascade.
    const CASCADE_ONLY: bool = false;
    /// All rows of one session that move.
    type Rows: Clone + PartialEq + serde::Serialize + Send + 'static;
    /// What `join` has to know besides the rows.
    type With: Send + Sync;

    /// Every row of the main Store, sorted.
    fn read_main(
        db: &mut sqlx::SqliteConnection,
        session: &str,
    ) -> impl Future<Output = Result<Self::Rows>> + Send;
    /// Make the main Store have exactly these rows of the session.
    fn write_main(
        db: &mut sqlx::SqliteConnection,
        session: &str,
        rows: &Self::Rows,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Main rows without a cascading foreign key need explicit cleanup
    /// in the transaction removing the marks of a confirmed purge.
    fn purge_main(
        _db: &mut sqlx::SqliteConnection,
        _session: &str,
    ) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Ok(()))
    }
    /// Every row of the ledger, sorted.
    fn read(db: &Connection, session: &str) -> Result<Self::Rows>;
    /// The ledger has none of the session yet.
    fn write(tx: &CoreTx<'_, Self>, session: &str, rows: &Self::Rows) -> Result<()>
    where
        Self: Sized;
    /// Remove every row of the session, also for its purge.
    fn clear(tx: &CoreTx<'_, Self>, session: &str) -> Result<()>
    where
        Self: Sized;
    /// Refuse a move, in either direction, while something is open.
    fn is_over(rows: &Self::Rows) -> Result<()>;

    /// The `kept` rows, with all that protects from the `other` ones, if there are any.
    /// An error refuses the choice. That is right while work goes on that `With` shows and
    /// that ends by itself, and never for what the rows say: nothing can end it while the
    /// session is in doubt. What has begun in either of them goes on as uncertain: held,
    /// and never sent again by itself.
    fn join(kept: Self::Rows, other: Option<&Self::Rows>, with: &Self::With) -> Result<Self::Rows>;
    /// What a person has to know about the rows of one side, without a secret.
    fn facts(rows: &Self::Rows) -> Value;
    /// What was in one of the `sides` and is not in the rows that `join` made of them,
    /// also if it is replaced there.
    fn loses(joined: &Self::Rows, sides: &[&Self::Rows]) -> Value;
    /// What a person can still read of both sides after the choice, in a file beside the
    /// ledger. A row that holds a secret has only its `facts` there.
    fn copy(rows: &Self::Rows) -> Result<Value> {
        Ok(serde_json::to_value(rows)?)
    }
}

/// Where the ledger is with each session, for all these parts.
pub(in crate::store) struct Places;

impl CoreTables for Places {
    const NAME: &'static str = "by_session";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_by_session_places(
            domain TEXT NOT NULL,
            session_id TEXT NOT NULL,
            step TEXT NOT NULL CHECK(step IN ('begun','home','main')),
            generation TEXT NOT NULL,
            -- The last restore of this file that somebody has dealt with.
            restored INTEGER,
            PRIMARY KEY(domain, session_id)
        ) STRICT, WITHOUT ROWID;
    "];
}

/// The open Home, for all these parts.
#[derive(Default)]
pub(in crate::store) struct BySession {
    ledger: std::sync::OnceLock<Ledger>,
    /// Held during a move, a recovery and a choice, and shared by every use.
    turn: RwLock<()>,
}

impl BySession {
    /// `None` while something moves, or without an open Home. The next pass sees it.
    pub(in crate::store) fn open(&self) -> Option<(tokio::sync::RwLockReadGuard<'_, ()>, Ledger)> {
        Some((self.turn.try_read().ok()?, self.ledger.get()?.clone()))
    }
}

/// Every session stays where it is, in all these parts.
pub struct Stay<'a> {
    store: &'a Store,
    _turn: tokio::sync::RwLockReadGuard<'a, ()>,
}

impl Stay<'_> {
    /// An index can identify a destination before we have a session handle.
    /// Select only its ID. The caller must still resolve ownership with
    /// `side_of` and read the receipt through the resulting handle.
    async fn indexed_session<D: SessionDomain>(
        &self,
        table: &'static str,
        query: &'static str,
        key: [String; 2],
    ) -> Result<Option<String>> {
        let ledger = self.store.by_session::<D>()?.0.clone();
        let home = self
            .store
            .moved
            .directory
            .get()
            .context("the Home is not open")?
            .clone();
        spawn_blocking(move || {
            ledger.read(|db| {
                let tx = db.unchecked_transaction()?;
                // Even a miss must come from the current file. Per-session
                // restore epochs are checked on the matching handles below.
                ensure!(
                    !ledger_restored_since(&tx, &home, recorded_restore(&tx)?)?,
                    "{OLDER_COPY}"
                );
                if !has_table(&tx, table)? {
                    return Ok(None);
                }
                Ok(tx.query_row(query, key, |row| row.get(0)).optional()?)
            })
        })
        .await?
    }

    /// The rows in the ledger, or `None` if the main Store has the session.
    ///
    /// # Errors
    /// When the session is in doubt, or a store cannot be read.
    pub(in crate::store) async fn side_of<D: SessionDomain>(
        &self,
        session: &str,
    ) -> Result<Option<Here<D>>> {
        let (mark, there, side) = self.store.both_marks::<D>(session, false).await?;
        let ended = |mark: &String| mark.starts_with("home:");
        ensure!(
            mark.as_ref().is_none_or(ended),
            "{} of this session unavailable: its move or a choice did not end",
            D::NAME
        );
        match side {
            Side::Main => Ok(None),
            Side::Home => {
                let there = there.context("the ledger has no such rows")?;
                self.store.here(session, there.generation).map(Some)
            }
            Side::Doubt(reason) => bail!("{} of this session lost: {reason}", D::NAME),
        }
    }
}

const MOVING: &str = "moving";
const HOME: &str = "home";
const RETURNING: &str = "returning";
/// Nobody may use the session. What was there before follows behind a colon, so that the
/// right file in its place ends the doubt. During a choice nothing follows.
const DOUBT: &str = "doubt";

/// The row of the ledger.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct There {
    /// `begun`: a move there has begun. `home`: the ledger has the rows. `main`: it had
    /// them, and the way back has ended.
    step: String,
    generation: String,
    restored: Option<i64>,
}

/// Where a session is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::store) enum Side {
    Main,
    Home,
    /// Nobody uses it before a person has chosen.
    Doubt(&'static str),
}

const CHOOSING: &str = "a choice has begun and did not end";
const OTHER_MARK: &str = "another release has written the mark";

/// `restored` is the last restore of this ledger.
fn judge(mark: Option<&str>, there: Option<&There>, restored: Option<i64>) -> Side {
    let mark = match mark.map(|mark| mark.split_once(':').unwrap_or((mark, ""))) {
        Some((DOUBT, "")) => return Side::Doubt(CHOOSING),
        Some((DOUBT, "none")) => None,
        Some((DOUBT, before)) => Some(before.split_once(':').unwrap_or((before, ""))),
        mark => mark,
    };
    let there = there.map(|there| (&*there.step, &*there.generation, there.restored));
    match (mark, there) {
        // Also a main Store from before the move, once the ledger has nothing any more.
        (None, None | Some(("begun" | "main", ..))) => Side::Main,
        (Some((MOVING, here)), Some(("begun", there, _))) if here == there => Side::Main,
        (Some((RETURNING, here)), Some(("main", there, _))) if here == there => Side::Main,
        (Some((MOVING | HOME | RETURNING, here)), Some(("home", there, seen))) if here == there => {
            if seen == restored {
                Side::Home
            } else {
                Side::Doubt(OLDER_COPY)
            }
        }
        (None | Some((MOVING | HOME | RETURNING, _)), _) => Side::Doubt(ANOTHER_MOVE),
        (Some(_), _) => Side::Doubt(OTHER_MARK),
    }
}

fn name<D: SessionDomain>(session: &str) -> String {
    format!("{}:{session}", D::NAME)
}

fn choice<D: SessionDomain>(session: &str) -> String {
    format!("choice:{}:{session}", D::NAME)
}

fn there(db: &Connection, domain: &str, session: &str) -> Result<Option<There>> {
    if !has_table(db, "core_by_session_places")? {
        return Ok(None);
    }
    let query = "SELECT step,generation,restored FROM core_by_session_places \
                 WHERE domain=? AND session_id=?";
    let row = |row: &rusqlite::Row<'_>| {
        Ok(There {
            step: row.get(0)?,
            generation: row.get(1)?,
            restored: row.get(2)?,
        })
    };
    Ok(db.query_row(query, [domain, session], row).optional()?)
}

/// The sessions that the ledger knows.
pub(in crate::store) fn sessions(db: &Connection, domain: &str) -> Result<Vec<String>> {
    if !has_table(db, "core_by_session_places")? {
        return Ok(Vec::new());
    }
    let query = "SELECT session_id FROM core_by_session_places WHERE domain=?";
    let mut query = db.prepare(query)?;
    let rows = query.query_map([domain], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn put<D: SessionDomain>(tx: &CoreTx<'_, D>, session: &str, step: &str, at: &str) -> Result<()> {
    let query = "INSERT INTO core_by_session_places VALUES(?,?,?,?,?) \
                 ON CONFLICT(domain,session_id) DO UPDATE SET step=excluded.step, \
                 generation=excluded.generation, restored=excluded.restored";
    let row = (D::NAME, session, step, at, recorded_restore(tx)?);
    tx.execute(query, row)?;
    Ok(())
}

/// Remove everything that the ledger has of the session. Repeating it changes nothing.
pub(in crate::store) fn forget<D: SessionDomain>(tx: &CoreTx<'_, D>, session: &str) -> Result<()> {
    if there(tx, D::NAME, session)?.is_some() {
        D::clear(tx, session)?;
        let row = "DELETE FROM core_by_session_places WHERE domain=? AND session_id=?";
        tx.execute(row, [D::NAME, session])?;
    }
    Ok(())
}

/// The ledger has the session, from the move that the main Store knows. This is the only
/// way to its rows: each method looks again in its own transaction, because another file
/// can be in the place of the ledger since [`Stay::side_of`], also an older copy from the
/// same move. A closure gets the ID of the session, and asks for no other one.
pub(in crate::store) struct Here<D> {
    at: Arc<At>,
    part: PhantomData<fn() -> D>,
}

struct At {
    session: String,
    generation: String,
    /// The state directory of the Home.
    home: PathBuf,
    ledger: Ledger,
}

impl At {
    fn check<D: SessionDomain>(&self, db: &Connection) -> Result<()> {
        let there = there(db, D::NAME, &self.session)?;
        let there = there.filter(|there| there.step == HOME && there.generation == self.generation);
        let there = there.with_context(|| format!("{} of this session are not here", D::NAME))?;
        ensure!(
            !ledger_restored_since(db, &self.home, there.restored)?,
            "{} of this session lost: {OLDER_COPY}",
            D::NAME
        );
        Ok(())
    }
}

impl<D: SessionDomain> Here<D> {
    /// Read committed rows, all from the same commit.
    ///
    /// # Errors
    /// When this ledger does not have the session any more, or `read` fails.
    pub(in crate::store) async fn rows<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Connection, &str) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let at = Arc::clone(&self.at);
        let read = move || {
            at.ledger.read(|db| {
                let tx = db.unchecked_transaction()?;
                at.check::<D>(&tx)?;
                read(&tx, &at.session)
            })
        };
        spawn_blocking(read).await?
    }

    /// Change rows in one commit.
    ///
    /// # Errors
    /// Like `rows`. Nothing has changed then.
    pub(in crate::store) async fn change<T: Send + 'static>(
        &self,
        write: impl FnOnce(&CoreTx<'_, D>, &str) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let at = Arc::clone(&self.at);
        let write = move |tx: &CoreTx<'_, D>| {
            at.check::<D>(tx)?;
            write(tx, &at.session)
        };
        self.at.ledger.core(WriteClass::Control, write).await
    }

    /// Join a commit of something else in the same ledger.
    ///
    /// # Errors
    /// When this ledger does not have the session any more. The whole commit has to fail.
    pub(in crate::store) fn within<'a, T: CoreTables>(
        &self,
        tx: &CoreTx<'a, T>,
    ) -> Result<CoreTx<'a, D>> {
        self.at.check::<D>(tx)?;
        Ok(tx.of::<D>())
    }
}

async fn read_mark(db: &mut sqlx::SqliteConnection, name: &str) -> Result<Option<String>> {
    let query = "SELECT request_hash FROM agent_api_operations \
                 WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2";
    let query = sql::query_scalar(query).bind(MARKS).bind(name);
    Ok(query.fetch_optional(db).await?)
}

async fn put_mark(db: &mut sqlx::SqliteConnection, name: &str, mark: Option<&str>) -> Result<()> {
    if let Some(mark) = mark {
        let query = sql::query(PUT_MARK).bind(MARKS).bind(name).bind(mark);
        query.execute(db).await?;
    } else {
        let query = sql::query(DROP_MARK).bind(MARKS).bind(name);
        query.execute(db).await?;
    }
    Ok(())
}

/// Any mark refuses new and changed rows. A purge of the session still takes the old ones
/// along, but not while both stores have the rows and one of them is about to lose them.
/// Call it in the transaction that writes the first mark.
async fn fence<D: SessionDomain>(db: &mut sqlx::SqliteConnection) -> Result<()> {
    ensure!(!D::MAIN.is_empty(), "{} name no table to fence", D::NAME);
    if D::CASCADE_ONLY {
        // With no child rows a cascade alone cannot protect a moving parent.
        let name = D::NAME;
        let trigger = format!("sessions_{name}_by_session_delete");
        sql::query(&format!("DROP TRIGGER IF EXISTS {trigger}"))
            .execute(&mut *db)
            .await?;
        sql::query(&format!(
            "CREATE TRIGGER {trigger} BEFORE DELETE ON sessions \
             WHEN EXISTS(SELECT 1 FROM agent_api_operations \
             WHERE owner_user_id='{MARKS}' AND parent_session_id='' \
             AND operation_id='{name}:'||OLD.id \
             AND (request_hash LIKE 'moving:%' OR request_hash LIKE 'returning:%')) \
             BEGIN SELECT RAISE(ABORT,'{name} of this session are moving'); END"
        ))
        .execute(&mut *db)
        .await?;
    }
    for (table, session) in D::MAIN {
        for (change, rows, when) in [
            ("INSERT", &["NEW"][..], ""),
            ("UPDATE", &["OLD", "NEW"][..], ""),
            (
                "DELETE",
                &["OLD"][..],
                "AND (request_hash LIKE 'moving:%' OR request_hash LIKE 'returning:%')",
            ),
        ] {
            let own = |row: &&str| format!("'{}:'||({})", D::NAME, session.replace("{}", row));
            let own: Vec<_> = rows.iter().map(own).collect();
            // SQLite removes the parent before cascading to its rows.
            let cascade;
            let when = if D::CASCADE_ONLY && change == "DELETE" {
                cascade = format!(
                    "AND EXISTS(SELECT 1 FROM sessions WHERE id=({}))",
                    session.replace("{}", "OLD")
                );
                &cascade
            } else {
                when
            };
            let named = format!("{table}_{}_by_session_{}", D::NAME, change.to_lowercase());
            let text = format!(
                "{named} BEFORE {change} ON {table} \
                 WHEN EXISTS(SELECT 1 FROM agent_api_operations \
                     WHERE owner_user_id='{MARKS}' AND parent_session_id='' \
                     AND operation_id IN ({}) {when}) \
                 BEGIN SELECT RAISE(ABORT,'{} of this session have moved'); END",
                own.join(","),
                D::NAME
            );
            let there =
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND sql=$1)";
            let create = format!("CREATE TRIGGER {text}");
            let there = sql::query_scalar(there).bind(&create);
            let there: bool = there.fetch_one(&mut *db).await?;
            if !there {
                // That of another release can have the name, with another SQL in `MAIN`.
                let old = format!("DROP TRIGGER IF EXISTS {named}");
                sql::query(&old).execute(&mut *db).await?;
                sql::query(&create).execute(&mut *db).await?;
            }
        }
    }
    Ok(())
}

fn step(point: &str) -> Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    faults::hit(point)?;
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = point;
    Ok(())
}

impl Store {
    /// The Home is open. Until then nothing says where a session is. `home` is the directory
    /// that `Origins::locate` got: with another one no moved session answers.
    pub(in crate::store) fn connect_by_session(&self, ledger: &Ledger, home: &Path) {
        let _ = self.moved.by_session.ledger.set(ledger.clone());
        let _ = self.moved.directory.set(home.to_owned());
    }

    fn by_session<D: SessionDomain>(&self) -> Result<(&Ledger, &sqlx::SqlitePool)> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let ledger = self.moved.by_session.ledger.get();
        let ledger = ledger.with_context(|| format!("{}: the Home is not open", D::NAME))?;
        Ok((ledger, &db.pool))
    }

    fn here<D: SessionDomain>(&self, session: &str, generation: String) -> Result<Here<D>> {
        let (ledger, _) = self.by_session::<D>()?;
        let home = self.moved.directory.get();
        let at = At {
            session: session.to_owned(),
            generation,
            home: home.context("the Home is not open")?.clone(),
            ledger: ledger.clone(),
        };
        Ok(Here {
            at: Arc::new(at),
            part: PhantomData,
        })
    }

    /// Of both stores. `after_all` waits for each commit that somebody has sent before, and
    /// perhaps does not wait for any more.
    async fn both_marks<D: SessionDomain>(
        &self,
        session: &str,
        after_all: bool,
    ) -> Result<(Option<String>, Option<There>, Side)> {
        let (ledger, pool) = self.by_session::<D>()?;
        let of = session.to_owned();
        let look = move |db: &Connection| Ok((there(db, D::NAME, &of)?, recorded_restore(db)?));
        let (there, restored) = if after_all {
            let look = move |tx: &CoreTx<'_, Places>| look(tx);
            ledger.core(WriteClass::Control, look).await?
        } else {
            let ledger = ledger.clone();
            let look = move || ledger.read(|db| look(&*db.unchecked_transaction()?));
            spawn_blocking(look).await??
        };
        let mark = read_mark(&mut *sql::acquire(pool).await?, &name::<D>(session)).await?;
        let side = judge(mark.as_deref(), there.as_ref(), restored);
        Ok((mark, there, side))
    }

    async fn change_mark<D: SessionDomain>(&self, session: &str, mark: Option<&str>) -> Result<()> {
        let (_, pool) = self.by_session::<D>()?;
        let mut tx = sql::immediate(pool, "by_session::mark").await?;
        if mark.is_some() {
            fence::<D>(&mut tx).await?;
        }
        put_mark(&mut tx, &name::<D>(session), mark).await?;
        sql::commit(tx).await?;
        Ok(())
    }

    /// Nobody moves a session, or chooses for one, as long as this lives. Take it once for
    /// an operation and ask it for every part: a second one in the same task waits for a
    /// move that waits for the first, for ever.
    pub async fn sessions_stay(&self) -> Stay<'_> {
        Stay {
            store: self,
            _turn: self.moved.by_session.turn.read().await,
        }
    }

    /// Finish what a crash has cut off, for every session of the part, and say which ones
    /// are in doubt, with the reason. They stay closed, and all others go on. For a start,
    /// before anything uses the part.
    ///
    /// # Errors
    /// When one of the stores cannot be read at all.
    pub(in crate::store) async fn recover_sessions<D: SessionDomain>(
        &self,
    ) -> Result<Vec<(String, String)>> {
        let _turn = self.moved.by_session.turn.write().await;
        let mut doubts = Vec::new();
        for session in self.known_sessions::<D>().await? {
            let (_, pool) = self.by_session::<D>()?;
            let live: (bool, bool) = sql::query_as(LOOK).bind(&session).fetch_one(pool).await?;
            if !live.0 {
                // Its purge removes the rest. Without one it can come back with another file.
                continue;
            }
            let reason = match self.recover::<D>(&session).await {
                Ok(Side::Main | Side::Home) => continue,
                Ok(Side::Doubt(reason)) => reason.to_owned(),
                Err(error) => format!("{error:#}"),
            };
            doubts.push((session, reason));
        }
        if !doubts.is_empty() {
            tracing::error!(
                domain = D::NAME,
                sessions = doubts.len(),
                command = D::COMMAND,
                "sessions are closed until a person has chosen a side for each"
            );
        }
        Ok(doubts)
    }

    /// Those with a mark or a row in the ledger.
    async fn known_sessions<D: SessionDomain>(&self) -> Result<BTreeSet<String>> {
        let (ledger, _) = self.by_session::<D>()?;
        let look = ledger.clone();
        let there = spawn_blocking(move || look.read(|db| sessions(db, D::NAME))).await??;
        let marks = self.marked_sessions(D::NAME).await?;
        Ok(there.into_iter().chain(marks).collect())
    }

    /// The sessions with a mark for this part, or the record of a choice.
    pub(in crate::store) async fn marked_sessions(&self, domain: &str) -> Result<Vec<String>> {
        let mut found = self.names_after(&format!("{domain}:")).await?;
        found.extend(self.names_after(&format!("choice:{domain}:")).await?);
        Ok(found)
    }

    /// The last thing of a purge, once the ledger has nothing of these sessions.
    pub(in crate::store) async fn forget_session_marks<D: SessionDomain>(
        &self,
        sessions: &BTreeSet<String>,
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(());
        };
        let mut tx = sql::immediate(&db.pool, "by_session::purge").await?;
        for session in sessions {
            put_mark(&mut tx, &name::<D>(session), None).await?;
            put_mark(&mut tx, &choice::<D>(session), None).await?;
            D::purge_main(&mut tx, session).await?;
        }
        sql::commit(tx).await?;
        Ok(())
    }

    /// What follows `prefix` in the names of the marks.
    async fn names_after(&self, prefix: &str) -> Result<Vec<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Vec::new());
        };
        let query = "SELECT substr(operation_id,length($2)+1) FROM agent_api_operations \
                     WHERE owner_user_id=$1 AND parent_session_id='' \
                     AND substr(operation_id,1,length($2))=$2";
        let query = sql::query_scalar(query).bind(MARKS).bind(prefix);
        Ok(query.fetch_all(&db.pool).await?)
    }

    /// Finish what was cut off. The turn is held.
    async fn recover<D: SessionDomain>(&self, session: &str) -> Result<Side> {
        let (ledger, _) = self.by_session::<D>()?;
        let (mark, there, side) = self.both_marks::<D>(session, true).await?;
        match side {
            Side::Main => {
                // The mark first: without the row it would look like another ledger.
                if mark.is_some() {
                    self.change_mark::<D>(session, None).await?;
                }
                if there.is_some() {
                    step("before the ledger forgets")?;
                    let of = session.to_owned();
                    let forget = move |tx: &CoreTx<'_, D>| forget(tx, &of);
                    ledger.core(WriteClass::Control, forget).await?;
                }
            }
            Side::Home => {
                let generation = there.map_or_default(|there| there.generation);
                let known = format!("{HOME}:{generation}");
                if mark.as_deref() != Some(&*known) {
                    self.change_mark::<D>(session, Some(&known)).await?;
                }
            }
            Side::Doubt(_) => {
                // The old rows must not change meanwhile, and a purge has to go through.
                let before = mark.as_deref().unwrap_or("none");
                if !before.starts_with(DOUBT) {
                    let doubt = format!("{DOUBT}:{before}");
                    self.change_mark::<D>(session, Some(&doubt)).await?;
                }
            }
        }
        Ok(side)
    }

    /// Move one session into the ledger, or back. The caller keeps everybody from its rows
    /// meanwhile. A failure leaves it on one side, and it can be repeated.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release writes the format and the host
    /// refuses every release that cannot read it. When something of the session is open,
    /// or it is in doubt.
    pub(in crate::store) async fn move_one_session<D: SessionDomain>(
        &self,
        session: &str,
        to_home: bool,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&D::FORMAT) && ledger_format::reader_floor(floor) >= D::FORMAT,
            "rollback_release_unverified"
        );
        if to_home {
            purge_list::listed(D::NAME)?;
        }
        let _turn = self.moved.by_session.turn.write().await;
        let (ledger, pool) = self.by_session::<D>()?;
        let found: (bool, bool) = sql::query_as(LOOK).bind(session).fetch_one(pool).await?;
        ensure!(found == (true, false), "the session is not here");
        let wanted = if to_home { Side::Home } else { Side::Main };
        match self.recover::<D>(session).await? {
            side if side == wanted => return Ok(()),
            Side::Doubt(reason) => bail!("{} of this session lost: {reason}", D::NAME),
            _ => {}
        }
        let install = ledger.clone();
        let install = move || {
            install.install_core::<Places>()?;
            install.install_core::<D>()
        };
        spawn_blocking(install).await??;
        let moved = if to_home {
            self.to_home::<D>(session, floor, writes).await
        } else {
            self.to_main::<D>(session).await
        };
        let Err(error) = moved else {
            return Ok(());
        };
        // It ended before the ledger decided, or only the answer was lost.
        if self.recover::<D>(session).await? == wanted {
            tracing::warn!(%error, "a session moved, but the answer was lost");
            return Ok(());
        }
        Err(error)
    }

    async fn to_home<D: SessionDomain>(
        &self,
        session: &str,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        let (ledger, pool) = self.by_session::<D>()?;
        let generation = uuid::Uuid::new_v4().simple().to_string();
        // So that this ledger can say later that nothing has moved.
        let (of, own, floor) = (session.to_owned(), generation.clone(), floor.to_owned());
        let begin = move |tx: &CoreTx<'_, D>| {
            ensure!(there(tx, D::NAME, &of)?.is_none(), "another move");
            ledger_format::mark_as(tx, &floor, D::FORMAT, writes)?;
            put(tx, &of, "begun", &own)
        };
        ledger.core(WriteClass::Control, begin).await?;
        step("after the move is prepared")?;
        let mark = format!("{MOVING}:{generation}");
        self.change_mark::<D>(session, Some(&mark)).await?;
        step("after the mark")?;
        let rows = D::read_main(&mut *sql::acquire(pool).await?, session).await?;
        D::is_over(&rows)?;
        step("before the ledger commit")?;
        let (of, own) = (session.to_owned(), generation.clone());
        let take = move |tx: &CoreTx<'_, D>| {
            let row = there(tx, D::NAME, &of)?;
            let own_move = row.is_some_and(|row| row.step == "begun" && row.generation == own);
            ensure!(own_move, "another move");
            D::write(tx, &of, &rows)?;
            ensure!(D::read(tx, &of)? == rows, "the imported {} differ", D::NAME);
            put(tx, &of, HOME, &own)
        };
        ledger.core(WriteClass::Control, take).await?;
        step("after the ledger commit")?;
        let mark = format!("{HOME}:{generation}");
        self.change_mark::<D>(session, Some(&mark)).await?;
        step("after the end is noted")
    }

    async fn to_main<D: SessionDomain>(&self, session: &str) -> Result<()> {
        let (ledger, pool) = self.by_session::<D>()?;
        let (look, of) = (ledger.clone(), session.to_owned());
        let read = move || {
            look.read(|db| {
                let tx = db.unchecked_transaction()?;
                let there = there(&tx, D::NAME, &of)?.context("the ledger has no such rows")?;
                Ok((D::read(&tx, &of)?, there.generation))
            })
        };
        let (rows, generation) = spawn_blocking(read).await??;
        D::is_over(&rows)?;
        let mut tx = sql::immediate(pool, "by_session::return").await?;
        fence::<D>(&mut tx).await?;
        // The fence looks at the mark. It is away inside this transaction only.
        put_mark(&mut tx, &name::<D>(session), None).await?;
        D::write_main(&mut tx, session, &rows).await?;
        let same = D::read_main(&mut tx, session).await? == rows;
        ensure!(same, "the returned {} differ", D::NAME);
        let mark = format!("{RETURNING}:{generation}");
        put_mark(&mut tx, &name::<D>(session), Some(&mark)).await?;
        step("before the main commit")?;
        sql::commit(tx).await?;
        step("after the mark")?;
        let own = generation.clone();
        let leave = move |tx: &CoreTx<'_, D>, session: &str| {
            ensure!(
                D::read(tx, session)? == rows,
                "the ledger has other {}",
                D::NAME
            );
            D::clear(tx, session)?;
            put(tx, session, "main", &own)
        };
        self.here::<D>(session, generation)?.change(leave).await?;
        step("after the ledger commit")?;
        // Removes the mark, and then the row of the ledger.
        self.recover::<D>(session).await?;
        Ok(())
    }
}

/// A joined transfer has no independent placement. The state mover owns
/// exclusion and checks its part in this transaction before entering here.
fn with_state<'a, D: SessionDomain>(
    tx: &crate::session_rows::Tx<'a>,
    session: &str,
    owner: u64,
) -> Result<CoreTx<'a, D>> {
    ensure!(
        crate::session_rows::generation(tx, session)? == Some(owner),
        "the session owner changed"
    );
    ensure!(
        there(tx, D::NAME, session)?.is_none(),
        "a separate session transfer must be settled first"
    );
    Ok(tx.of::<D>())
}
