//! The purge of a session that its actor has.
//!
//! One commit of the ledger decides. It removes what the actor has of the session, and
//! notes what the main Store still has to do: which worktree and which conversations at
//! the Provider nobody needs any more. The rows of the main Store do not say that, because
//! those of a moved session can be old. Then the main Store deletes the session and records
//! both, and last the session loses its owner in the ledger. A crash after the first commit
//! leaves the rest to [`Store::finish_purges`].
//!
//! The note of the purge stays. So an older main Store that still has the session cannot
//! bring it back, and nothing is deleted because of it: a person decides. Only the receipt
//! of this very decision says that the main Store has done its part. Another copy can have
//! purged the session on its own, from rows that name another worktree.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::task::spawn_blocking;

use super::{StorageBackend, Store, purge_list, worktree_deletions::Worktree};
#[cfg(any(test, feature = "test-support"))]
use crate::store::preferences::faults;
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    file_origin::has_table,
    ledger_format, session_binding, session_details,
    session_rows::{self, SessionTables},
    store::{
        eval_sources::pre_delete::begin_purge_of,
        managed_calls::expire_approvals_for_locked_sqlite,
        native_conversation_purges::PurgedSessionNativeScope, observed_sql as sql, session_fence,
        session_marks::generation_of, session_work::moved_purge_guards,
    },
};

pub(super) mod birth;
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
mod found;
mod kept;
mod older;

/// The format of the rest of a session's state, with the notes of purges: an older release
/// would give a purged session back to the Hub. Only tests have a number for it. The real
/// one comes into `ledger_format` with the reader, and until then nothing is purged.
#[cfg(any(test, feature = "test-support"))]
const TEST_SESSION_STATE: u32 = 1017;

/// The key in `settings` of the decision that this main Store has carried out. The session
/// ID follows.
pub(in crate::store) const RECEIPT: &str = "session_ledger:purged:";

/// What the main Store keeps there: every setting is JSON.
pub(in crate::store) fn receipt_of(decision: &str) -> String {
    Value::from(decision).to_string()
}

/// The name of the actor of a session starts with it.
const ACTOR: &str = "session:";

pub struct PurgeTables;

impl CoreTables for PurgeTables {
    const NAME: &'static str = "purge";
    const STEPS: &'static [&'static str] = &["
        -- Every session that was purged here, for good.
        CREATE TABLE core_purge_sessions(
            session_id TEXT PRIMARY KEY,
            generation INTEGER NOT NULL,
            -- Names this decision, and the main Store keeps it as its receipt.
            decision TEXT NOT NULL,
            deleted_at_ms INTEGER NOT NULL,
            -- What the main Store still has to do, as JSON. NULL once it is done.
            rest TEXT,
            at_ms INTEGER NOT NULL,
            -- What nobody had read when the session ended in an older ledger, as JSON.
            unread TEXT
        ) STRICT;
        CREATE INDEX core_purge_open ON core_purge_sessions(session_id)
            WHERE rest IS NOT NULL;
    "];
}

pub type Tx<'a> = CoreTx<'a, PurgeTables>;

/// What the main Store records when it deletes the session. It comes from the rows of the
/// ledger, in the commit that decides.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rest {
    /// `None` if the session had no worktree of its own, or it is not certain. The main
    /// Store then notes that nothing may be removed for it.
    pub worktree: Option<Worktree>,
    pub natives: Vec<PurgedSessionNativeScope>,
}

/// A purge that the ledger has decided, and the main Store has not finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Decided {
    pub session: String,
    generation: u64,
    pub decision: String,
    pub deleted_at_ms: i64,
    pub rest: Rest,
}

fn has_tables(db: &Connection) -> Result<bool> {
    let query = "SELECT EXISTS(SELECT 1 FROM sqlite_schema \
         WHERE type='table' AND name='core_purge_sessions')";
    Ok(db.query_row(query, [], |row| row.get(0))?)
}

/// What a start has to know of a purge.
pub(in crate::store) struct Purged {
    pub generation: u64,
    pub decision: String,
    pub deleted_at_ms: i64,
    /// The main Store has still something to do for it.
    pub goes_on: bool,
}

/// Every session that was purged in this ledger.
///
/// # Errors
/// When the ledger cannot be read.
pub(in crate::store) fn purged(db: &Connection) -> Result<BTreeMap<String, Purged>> {
    if !has_tables(db)? {
        return Ok(BTreeMap::new());
    }
    let mut query = db.prepare(
        "SELECT session_id, generation, decision, deleted_at_ms, rest IS NOT NULL
         FROM core_purge_sessions",
    )?;
    let rows = query.query_map([], |row| {
        let purged = Purged {
            generation: row.get(1)?,
            decision: row.get(2)?,
            deleted_at_ms: row.get(3)?,
            goes_on: row.get(4)?,
        };
        Ok((row.get(0)?, purged))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every open purge by its session. One that cannot be read does not hide the others.
fn decided(db: &Connection) -> Result<Vec<(String, Result<Decided>)>> {
    if !has_tables(db)? {
        return Ok(Vec::new());
    }
    let mut query = db.prepare(
        "SELECT session_id, generation, deleted_at_ms, rest, decision FROM core_purge_sessions
         WHERE rest IS NOT NULL ORDER BY session_id",
    )?;
    let mut rows = query.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let session: String = row.get(0)?;
        let (generation, deleted_at_ms) = (row.get(1)?, row.get(2)?);
        let (rest, decision): (String, String) = (row.get(3)?, row.get(4)?);
        let rest = serde_json::from_str(&rest).context("read what a purge has left to do");
        let purge = rest.map(|rest| Decided {
            session: session.clone(),
            generation,
            decision,
            deleted_at_ms,
            rest,
        });
        found.push((session, purge));
    }
    Ok(found)
}

/// What may write the note of a purge.
struct Gate {
    format: u32,
    writes: &'static [u32],
    /// The file with the reader floor of the host.
    floor: PathBuf,
}

impl Gate {
    fn open(&self, tx: &Tx<'_>) -> Result<()> {
        ledger_format::mark_as(tx, &self.floor, self.format, self.writes)
    }
}

/// The owner entry stays, so the rows of the main Store cannot pass for a session of the
/// Hub before they are gone.
fn decide(tx: &Tx<'_>, purge: &Decided, revision: i64, at_ms: i64, gate: &Gate) -> Result<()> {
    let id = &purge.session;
    ensure!(
        session_rows::generation(tx, id)? == Some(purge.generation),
        "another move of this session has happened"
    );
    ensure!(
        purge.rest.natives.iter().all(|of| of.session_id == *id),
        "a conversation of another session"
    );
    gate.open(tx)?;
    tx.end_actor(&format!("{ACTOR}{id}"), revision)?;
    note(tx, purge, Some(&purge.rest), at_ms)
}

/// Note the purge, and remove what the ledger has of the session but its owner entry.
fn note(tx: &Tx<'_>, purge: &Decided, rest: Option<&Rest>, at_ms: i64) -> Result<()> {
    let id = &purge.session;
    let transfer: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_session_transfers WHERE session_id=? AND ended=0)",
        [id],
        |row| row.get(0),
    )?;
    ensure!(!transfer, "a draft is on its way to or from this session");
    tx.execute(
        "INSERT INTO core_purge_sessions VALUES(?,?,?,?,?,?,NULL)",
        params![
            id,
            purge.generation,
            purge.decision,
            purge.deleted_at_ms,
            rest.map(serde_json::to_string).transpose()?,
            at_ms
        ],
    )?;
    overwriting(tx, || {
        session_rows::forget(&tx.of::<SessionTables>(), id)?;
        forget_state(&tx.of::<SessionTables>(), id)?;
        birth::forget(tx, id)?;
        purge_list::forget(tx, id)
    })
}

/// Overwrite in the ledger what `delete` takes out of it. Without this the text stays in the
/// file until its pages are used again. The setting is that of the connection.
fn overwriting<T>(tx: &Tx<'_>, delete: impl FnOnce() -> Result<T>) -> Result<T> {
    let set = |on: i64| {
        tx.query_row(&format!("PRAGMA secure_delete={on}"), [], |row| {
            row.get::<_, i64>(0)
        })
    };
    let before: i64 = tx.query_row("PRAGMA secure_delete", [], |row| row.get(0))?;
    ensure!(set(1)? == 1, "the ledger would keep the text");
    let done = delete();
    set(before)?;
    done
}

/// The rest of its state, once a release makes these tables.
fn forget_state(tx: &session_rows::Tx<'_>, id: &str) -> Result<()> {
    if has_table(tx, "core_session_parts")? {
        session_binding::rows::forget(tx, id)?;
        // Who has the state only matters for a session that can come back.
        let part = "DELETE FROM core_session_parts WHERE session_id=?";
        tx.execute(part, [id])?;
    }
    if has_table(tx, "core_session_details")? {
        session_details::rows::forget(tx, id)?;
    }
    Ok(())
}

/// What the main Store has of a session whose purge is decided.
enum Left {
    /// The very session of the decision.
    Row,
    /// It has noted this purge.
    Nothing,
}

async fn left(db: &mut sqlx::SqliteConnection, purge: &Decided) -> Result<Left> {
    let (row, receipt, mark): (Option<Option<i64>>, Option<String>, Option<String>) = {
        let row = sql::query_scalar("SELECT deleted_at_ms FROM sessions WHERE id=$1")
            .bind(&purge.session)
            .fetch_optional(&mut *db)
            .await?;
        let receipt = sql::query_scalar("SELECT value FROM settings WHERE key=$1")
            .bind(format!("{RECEIPT}{}", purge.session))
            .fetch_optional(&mut *db)
            .await?;
        let mark = sql::query_scalar("SELECT value FROM settings WHERE key=$1")
            .bind(format!("{}{}", session_fence::MARK, purge.session))
            .fetch_optional(&mut *db)
            .await?;
        (row, receipt, mark)
    };
    match (row, receipt, mark) {
        (None, Some(receipt), None) if receipt == receipt_of(&purge.decision) => Ok(Left::Nothing),
        (Some(deleted), None, Some(mark))
            if deleted == Some(purge.deleted_at_ms)
                && generation_of(&mark) == Some(purge.generation) =>
        {
            Ok(Left::Row)
        }
        _ => bail!(
            "the main Store is not the one in which this session was deleted; nothing of it \
             is removed"
        ),
    }
}

async fn read<T: Send + 'static>(
    ledger: &Ledger,
    read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let ledger = ledger.clone();
    spawn_blocking(move || ledger.read(read)).await?
}

impl Store {
    /// Go on as the first release that purges the sessions of actors, on a host that
    /// refuses every older one. `directory` gets the file with its floor.
    ///
    /// # Panics
    /// When the file cannot be written.
    #[cfg(any(test, feature = "test-support"))]
    pub fn purges_for_test(&self, directory: &Path) {
        let floor = directory.join("purge-floor.json");
        let text = format!(r#"{{"schema":1,"readerSchema":{TEST_SESSION_STATE}}}"#);
        std::fs::write(&floor, text).unwrap();
        self.moved.sessions.set_floor(floor);
        self.moved.write_formats(&[TEST_SESSION_STATE]);
    }

    /// The format of the notes, if this release writes it.
    #[cfg(any(test, feature = "test-support"))]
    fn purge_format(&self) -> Option<u32> {
        let writes = self.moved.writes().contains(&TEST_SESSION_STATE);
        writes.then_some(TEST_SESSION_STATE)
    }

    #[cfg(not(any(test, feature = "test-support")))]
    #[expect(clippy::unused_self, reason = "a test asks a later release")]
    const fn purge_format(&self) -> Option<u32> {
        None
    }

    /// Whether the note of a purge may come into the ledger.
    fn purge_gate(&self) -> Result<Gate> {
        let format = self.purge_format();
        let format = format.context("this release does not purge the sessions of actors")?;
        let floor = self.moved.sessions.floor();
        let floor = floor.context("rollback_release_unverified")?;
        ensure!(
            ledger_format::reader_floor(&floor) >= format,
            "rollback_release_unverified"
        );
        Ok(Gate {
            format,
            writes: self.moved.writes(),
            floor,
        })
    }

    /// Purge a deleted session that its actor has. `at_rest` is called in the commit that
    /// decides, which also ends the actor. It answers with the revision of the actor whose
    /// state said that the session is at rest, and a turn since then refuses the purge. It
    /// may not wait for the main Store, which is locked meanwhile. What the main Store has
    /// to do comes from the rows of the ledger in that commit. `false`: its time is not
    /// over, or work keeps it.
    ///
    /// # Errors
    /// Before the decision nothing has changed, and `LedgerBusy` asks for another try
    /// later. After it, [`Store::finish_purges`] goes on.
    pub async fn purge_moved(
        &self,
        ledger: &Ledger,
        session: &str,
        retention_days: i64,
        at_rest: impl FnOnce(&Tx<'_>, u64) -> Result<i64> + Send + 'static,
    ) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        ensure!(
            self.every_session_held().is_none(),
            "all sessions are held, so none is purged"
        );
        let gate = self.purge_gate()?;
        install(ledger).await?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let moved = self.moved_work(None, now_ms).await?;
        let Some((mut tx, _)) = Box::pin(begin_purge_of(self, &db.pool, session)).await? else {
            return Ok(false);
        };
        let ids = [session.to_owned()];
        expire_approvals_for_locked_sqlite(&mut tx, &ids, now_ms).await?;
        let due: Option<(i64, String)> = sql::query_as(&format!(
            "SELECT deleted_at_ms, mark.value FROM sessions \
             JOIN settings AS mark ON mark.key = '{}' || sessions.id \
             WHERE id = $1 AND deleted_at_ms IS NOT NULL \
             AND COALESCE(purge_after_at_ms, deleted_at_ms + $2) <= $3 {}",
            session_fence::MARK,
            moved_purge_guards(&moved)
        ))
        .bind(session)
        .bind(retention_days.saturating_mul(86_400_000))
        .bind(now_ms)
        .fetch_optional(&mut *tx)
        .await
        .context("look whether a moved session can be purged")?;
        let Some((deleted_at_ms, mark)) = due.filter(|_| !moved.keeps().contains(session)) else {
            return Ok(false);
        };
        let generation = generation_of(&mark);
        let generation = generation.context("this session is moving, or it is held")?;
        let mut purge = Decided {
            session: session.to_owned(),
            generation,
            decision: uuid::Uuid::new_v4().to_string(),
            deleted_at_ms,
            rest: Rest::default(),
        };
        let others: Vec<String> = sql::query_scalar("SELECT cwd FROM sessions WHERE id<>$1")
            .bind(session)
            .fetch_all(&mut *tx)
            .await
            .context("look where the other sessions work")?;
        let done = {
            let mut purge = purge.clone();
            // The main Store is locked, so this may not stand in line.
            ledger.core_now::<PurgeTables, _>(move |tx| {
                let revision = at_rest(tx, generation)?;
                purge.rest = found::rest(tx, &purge.session, &others)?;
                decide(tx, &purge, revision, now_ms, &gate)?;
                #[cfg(any(test, feature = "test-support"))]
                faults::hit("inside the purge commit")?;
                Ok(())
            })
        };
        let done = done.await;
        // Whatever the commit reported, the ledger tells whether it happened.
        let stored = read(ledger, decided).await?.into_iter();
        let Some((_, stored)) = stored.into_iter().find(|(id, _)| id == session) else {
            done?;
            bail!("the commit did not decide the purge");
        };
        let stored = stored?;
        purge.rest.clone_from(&stored.rest);
        ensure!(
            stored == purge,
            "the ledger has another purge of this session"
        );
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the purge commit")?;
        self.finish(ledger, tx, &purge, now_ms).await?;
        Ok(true)
    }

    /// [`Self::finish_purges`] in the ledger of this Home, once it is open. For each start
    /// and each sweep: an error of the main Store after the decision leaves the rest to it.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    pub async fn finish_open_purges(&self) -> Result<usize> {
        match self.moved.sessions.ledger() {
            Some(ledger) => self.finish_purges(ledger).await,
            None => Ok(0),
        }
    }

    /// Go on with every purge that the ledger has decided. Repeating it does no harm. One
    /// that cannot go on stays as it is, with the reason in the log. Returns how many are
    /// finished.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    pub async fn finish_purges(&self, ledger: &Ledger) -> Result<usize> {
        if self.every_session_held().is_some() {
            return Ok(0);
        }
        let mut finished = 0;
        for (session, purge) in read(ledger, decided).await? {
            let done = match purge {
                Ok(purge) => self.go_on(ledger, &purge).await,
                Err(error) => Err(error),
            };
            match done {
                Ok(()) => finished += 1,
                Err(error) => tracing::error!(
                    session,
                    error = %format_args!("{error:#}"),
                    "the purge of a session cannot be finished"
                ),
            }
        }
        Ok(finished)
    }

    async fn go_on(&self, ledger: &Ledger, purge: &Decided) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut tx = sql::begin(&db.pool).await?;
        let found = left(&mut tx, purge).await?;
        tx.rollback().await?;
        if matches!(found, Left::Nothing) {
            return end(ledger, purge.session.clone(), purge.generation).await;
        }
        let ready = Box::pin(begin_purge_of(self, &db.pool, &purge.session)).await?;
        let (tx, _) = ready.context("its transcript cannot be read now")?;
        self.finish(ledger, tx, purge, now_ms).await
    }

    /// The part of the main Store, in one commit, and the end in the ledger.
    async fn finish(
        &self,
        ledger: &Ledger,
        mut tx: sqlx::Transaction<'_, sqlx::Sqlite>,
        purge: &Decided,
        now_ms: i64,
    ) -> Result<()> {
        // Another one can have done it since.
        if matches!(left(&mut tx, purge).await?, Left::Row) {
            session_fence::open(&mut tx, &purge.session).await?;
            let deleted_at = Some(purge.deleted_at_ms);
            super::sqlite::delete_decided_sqlite(
                &mut tx,
                &purge.session,
                deleted_at,
                &purge.rest,
                now_ms,
            )
            .await?;
            confirm(&mut tx, &purge.session, &purge.decision).await?;
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("inside the purge of the main Store")?;
        }
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the purge of the main Store")?;
        end(ledger, purge.session.clone(), purge.generation).await
    }

    /// The decision that this main Store has carried out, if it has nothing else of the
    /// session. An older ledger does not know it.
    pub(in crate::store) async fn purged_here(&self, session: &str) -> Result<Option<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(None);
        };
        let receipt: Option<String> = sql::query_scalar(
            "SELECT value FROM settings WHERE key=$1 \
             AND NOT EXISTS(SELECT 1 FROM sessions WHERE id=$2)",
        )
        .bind(format!("{RECEIPT}{session}"))
        .bind(session)
        .fetch_optional(&db.pool)
        .await
        .context("look whether this session was purged here")?;
        let decision = receipt.map(|receipt| serde_json::from_str(&receipt));
        decision.transpose().context("read the receipt of a purge")
    }

    /// A person says that this ledger is older than the purge that the main Store has
    /// carried out. End the actor, which would get the session back otherwise, and note the
    /// same decision. The session was at rest then, so what is open here is over.
    /// [`Self::stay_deleted`] does the rest, also after an error here.
    ///
    /// # Errors
    /// Nothing has changed then.
    pub(in crate::store) async fn purge_again(
        &self,
        ledger: &Ledger,
        session: &str,
        decision: String,
    ) -> Result<()> {
        let gate = self.purge_gate()?;
        install(ledger).await?;
        let (session, now_ms) = (session.to_owned(), chrono::Utc::now().timestamp_millis());
        let commit = move |tx: &Tx<'_>| {
            gate.open(tx)?;
            let owned = session_rows::generation(tx, &session)?;
            let unread = older::close(tx, &session, now_ms)?;
            let purge = Decided {
                generation: owned.unwrap_or(0),
                decision,
                deleted_at_ms: now_ms,
                rest: Rest::default(),
                session,
            };
            note(tx, &purge, None, now_ms)?;
            let keep = "UPDATE core_purge_sessions SET unread=? WHERE session_id=?";
            let unread = (!unread.is_null()).then(|| unread.to_string());
            tx.execute(keep, params![unread, purge.session])?;
            if let Some(generation) = owned {
                session_rows::disown(&tx.of::<SessionTables>(), &purge.session, generation)?;
            }
            Ok(())
        };
        let done = ledger.core::<PurgeTables, _>(WriteClass::Control, commit);
        done.await.context("note a purge in an older ledger")
    }

    /// A person says that a session stays deleted, although this main Store is another
    /// copy than the one in which it was deleted. Its rows here go. Nothing outside the
    /// databases does: not the worktree, and no conversation at the Provider, because it is
    /// not certain which ones are meant. The decision in the ledger stays as it is.
    ///
    /// # Errors
    /// When the ledger has not purged it, or work of it is still open here. Repeat the same
    /// call after any other error.
    pub(in crate::store) async fn stay_deleted(
        &self,
        ledger: &Ledger,
        session: &str,
        note: (&str, &Value),
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let purge = read(ledger, purged).await?.remove(session);
        let purge = purge.context("the ledger has not deleted this session for good")?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let moved = self.moved_work(None, now_ms).await?;
        let there: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
            .bind(session)
            .fetch_one(&db.pool)
            .await?;
        let mut tx = if there {
            let ready = Box::pin(begin_purge_of(self, &db.pool, session)).await?;
            ready.context("its transcript cannot be read now")?.0
        } else {
            sql::immediate(&db.pool, "session_lineage::stay_deleted").await?
        };
        if there {
            let free: bool = sql::query_scalar(&format!(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1 {})",
                moved_purge_guards(&moved)
            ))
            .bind(session)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(
                free && !moved.keeps().contains(session),
                "work of this session is still open here, so its rows stay for now"
            );
        }
        // It has none if an earlier call did this part.
        let marked: bool = sql::query_scalar(session_fence::HAS_LEFT)
            .bind(session)
            .fetch_one(&mut *tx)
            .await?;
        if marked {
            session_fence::open(&mut tx, session).await?;
        }
        if there {
            let nothing = Rest::default();
            super::sqlite::delete_decided_sqlite(&mut tx, session, None, &nothing, now_ms).await?;
        } else {
            let note = "INSERT INTO session_purges(session_id, purged_at_ms) VALUES($1,$2) \
                        ON CONFLICT(session_id) DO NOTHING";
            sql::query(note)
                .bind(session)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
            let own: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key=$1")
                .bind(format!("{RECEIPT}{session}"))
                .fetch_optional(&mut *tx)
                .await?;
            // This copy can have purged it on its own, with a worktree of another time.
            if own != Some(receipt_of(&purge.decision)) {
                super::worktree_deletions::put_sqlite(&mut tx, session, None).await?;
            }
        }
        confirm(&mut tx, session, &purge.decision).await?;
        put_setting(&mut tx, note.0, &note.1.to_string()).await?;
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after a session stayed deleted")?;
        if purge.goes_on {
            end(ledger, session.to_owned(), purge.generation).await?;
        }
        Ok(())
    }
}

/// The tables come with the first purge. A write just before it would only make the writer
/// busy.
async fn install(ledger: &Ledger) -> Result<()> {
    if read(ledger, has_tables).await? {
        return Ok(());
    }
    let ledger = ledger.clone();
    spawn_blocking(move || ledger.install_core::<PurgeTables>()).await?
}

async fn put_setting(tx: &mut sqlx::SqliteConnection, key: &str, value: &str) -> Result<()> {
    let query = "INSERT INTO settings(key, value) VALUES($1, $2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value";
    sql::query(query).bind(key).bind(value).execute(tx).await?;
    Ok(())
}

/// The receipt of the main Store, in the commit that does its part.
async fn confirm(tx: &mut sqlx::SqliteConnection, session: &str, decision: &str) -> Result<()> {
    let receipt = receipt_of(decision);
    put_setting(tx, &format!("{RECEIPT}{session}"), &receipt).await
}

/// The main Store has done its part.
async fn end(ledger: &Ledger, session: String, generation: u64) -> Result<()> {
    ledger
        .core::<PurgeTables, _>(WriteClass::Control, move |tx| {
            tx.execute(
                "UPDATE core_purge_sessions SET rest=NULL WHERE session_id=? AND generation=?",
                params![session, generation],
            )?;
            session_rows::disown(&tx.of::<SessionTables>(), &session, generation)
        })
        .await
        .context("end a purge in the ledger")
}

/// Every purge in the ledger under `home`, before anything has opened it.
pub(in crate::store) fn purged_under(home: &Path) -> Result<BTreeMap<String, Purged>> {
    match crate::store::ledger_place::open_read_only(home)? {
        Some(db) => purged(&db),
        None => Ok(BTreeMap::new()),
    }
}

#[cfg(test)]
#[path = "moved_purge_tests.rs"]
mod tests;
